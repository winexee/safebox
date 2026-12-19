#!/usr/bin/env python3
"""Shared helpers for SafeBox benchmark suite (isolation, telemetry, sanitization)."""

from __future__ import annotations

import json
import os
import platform
import re
import subprocess
import time
from typing import Any

_HOME_USER_RE = re.compile(r"/home/[A-Za-z0-9._-]+")
_CINNAMON_COMMS = {
    "cinnamon",
    "cinnamon2d",
    "cinnamon-sessio",
    "cinnamon-session",
    "cinnamon-screen",
    "cinnamon-screensaver",
    "cinnamon-killer",
    "cinnamon-killer-daemon",
}


def sanitize_text(
    text: str,
    repo_root: str | None = None,
    tmp_root: str | None = None,
) -> str:
    """Replace user-specific filesystem paths with neutral placeholders."""
    out = text
    if tmp_root:
        norm_tmp = tmp_root.rstrip("/")
        if norm_tmp:
            out = out.replace(norm_tmp, "<TMP_BENCH>")
    if repo_root:
        norm_repo = repo_root.rstrip("/")
        if norm_repo:
            out = out.replace(norm_repo, "<REPO>")
    home = os.environ.get("HOME", "").rstrip("/")
    if home and home not in ("/", "/tmp"):
        out = out.replace(home, "<HOME>")
    out = _HOME_USER_RE.sub("<HOME>", out)
    # Also mask current user's /root home if running as root inside a container/VM
    if os.geteuid() == 0:
        out = re.sub(r"(?<![A-Za-z0-9_])/root(?=/|$)", "<HOME>", out)
    return out


def sanitize_json(
    obj: Any,
    repo_root: str | None = None,
    tmp_root: str | None = None,
) -> Any:
    """Recursively sanitize all strings and dict keys inside a JSON-compatible value."""
    if isinstance(obj, str):
        return sanitize_text(obj, repo_root=repo_root, tmp_root=tmp_root)
    if isinstance(obj, list):
        return [sanitize_json(item, repo_root=repo_root, tmp_root=tmp_root) for item in obj]
    if isinstance(obj, dict):
        return {
            sanitize_text(str(k), repo_root=repo_root, tmp_root=tmp_root): sanitize_json(
                v, repo_root=repo_root, tmp_root=tmp_root
            )
            for k, v in obj.items()
        }
    return obj


def read_mem_kib(pid: int | None) -> tuple[int | None, int | None]:
    """Read (RSS KiB, PSS KiB) from /proc/<pid>/smaps_rollup (VmRSS fallback). Never returns fake 0."""
    if not pid or pid <= 0:
        return None, None
    rss_kib: int | None = None
    pss_kib: int | None = None
    try:
        with open(f"/proc/{pid}/smaps_rollup", encoding="utf-8") as fh:
            for line in fh:
                if line.startswith("Rss:"):
                    rss_kib = int(line.split()[1])
                elif line.startswith("Pss:"):
                    pss_kib = int(line.split()[1])
    except (OSError, ValueError, IndexError):
        pass
    if rss_kib is None:
        try:
            with open(f"/proc/{pid}/status", encoding="utf-8") as fh:
                for line in fh:
                    if line.startswith("VmRSS:"):
                        rss_kib = int(line.split()[1])
                        break
        except (OSError, ValueError, IndexError):
            pass
    return rss_kib, pss_kib


def read_cpu_ticks(pid: int | None) -> int | None:
    """Read total user+kernel CPU jiffies for pid from /proc/<pid>/stat."""
    if not pid or pid <= 0:
        return None
    try:
        with open(f"/proc/{pid}/stat", encoding="utf-8") as fh:
            raw = fh.read()
        fields = raw.rsplit(")", 1)[1].split()
        return int(fields[11]) + int(fields[12])
    except (OSError, ValueError, IndexError):
        return None


def find_free_display(start: int = 60, end: int = 99) -> str:
    """Find an unused X11 display number between start and end (inclusive)."""
    for num in range(start, end + 1):
        sock = f"/tmp/.X11-unix/X{num}"
        lock = f"/tmp/.X{num}-lock"
        if not os.path.exists(sock) and not os.path.exists(lock):
            return f":{num}"
    raise RuntimeError(f"No free X11 display available in range :{start}..:{end}")


def resolve_core_bin(repo_root: str, override: str | None = None) -> str:
    """Locate safebox-core executable (explicit override -> release build -> PATH)."""
    if override:
        if os.path.isfile(override) and os.access(override, os.X_OK):
            return override
        raise FileNotFoundError(f"Configured safebox-core binary not executable: {override}")
    rel = os.path.join(repo_root, "target/release/safebox-core")
    if os.path.isfile(rel) and os.access(rel, os.X_OK):
        return rel
    for entry in os.environ.get("PATH", "").split(os.pathsep):
        cand = os.path.join(entry, "safebox-core")
        if os.path.isfile(cand) and os.access(cand, os.X_OK):
            return cand
    raise FileNotFoundError("safebox-core binary not found")


def detect_active_user_session(core_bin: str) -> tuple[bool, str | None]:
    """Check whether the caller already has an active SafeBox session running."""
    try:
        res = subprocess.run(
            [core_bin, "status", "--json"],
            capture_output=True,
            text=True,
            timeout=5,
        )
        if res.returncode == 0 and res.stdout.strip():
            data = json.loads(res.stdout)
            if data.get("running"):
                return True, f"safebox-core reports active session (PID {data.get('core_pid')})"
    except (OSError, ValueError, subprocess.SubprocessError):
        pass

    try:
        sc = subprocess.run(
            ["systemctl", "--user", "is-active", "safebox-app.scope"],
            capture_output=True,
            text=True,
            timeout=5,
        )
        if sc.returncode == 0 and sc.stdout.strip() == "active":
            return True, "systemd user unit safebox-app.scope is currently active"
    except (OSError, subprocess.SubprocessError):
        pass
    return False, None


def build_isolated_env(
    iso_dir: str,
    bin_dir: str | None = None,
    share_dir: str | None = None,
    preserve_systemd_bus: bool = True,
) -> dict[str, str]:
    """Build an isolated environment that never touches the caller's real ~/.config/safebox."""
    env = os.environ.copy()
    env.pop("WAYLAND_DISPLAY", None)
    env["HOME"] = iso_dir
    env["XDG_CONFIG_HOME"] = os.path.join(iso_dir, "config")
    env["XDG_DATA_HOME"] = os.path.join(iso_dir, "data")
    env["XDG_CACHE_HOME"] = os.path.join(iso_dir, "cache")
    env["XDG_RUNTIME_DIR"] = os.path.join(iso_dir, "run")
    for key in ("XDG_CONFIG_HOME", "XDG_DATA_HOME", "XDG_CACHE_HOME", "XDG_RUNTIME_DIR"):
        os.makedirs(env[key], mode=0o700, exist_ok=True)
    env["NO_AT_BRIDGE"] = "1"
    env["GSK_RENDERER"] = "cairo"
    env["GDK_BACKEND"] = "x11"
    env["GTK_USE_PORTAL"] = "0"
    if bin_dir and os.path.isdir(bin_dir):
        env["SAFEBOX_BIN_DIR"] = bin_dir
        env["PATH"] = f"{bin_dir}{os.pathsep}{env.get('PATH', '/usr/local/bin:/usr/bin:/bin')}"
    if share_dir and os.path.isdir(share_dir):
        env["SAFEBOX_SHARE_DIR"] = share_dir
    if preserve_systemd_bus:
        existing_bus = os.environ.get("DBUS_SESSION_BUS_ADDRESS")
        if existing_bus:
            env["DBUS_SESSION_BUS_ADDRESS"] = existing_bus
        else:
            uid = os.getuid()
            bus_sock = f"/run/user/{uid}/bus"
            if os.path.exists(bus_sock):
                env["DBUS_SESSION_BUS_ADDRESS"] = f"unix:path={bus_sock}"
    return env


def read_ubuntu_version() -> str:
    """Read PRETTY_NAME / VERSION_ID from /etc/os-release."""
    data: dict[str, str] = {}
    try:
        with open("/etc/os-release", encoding="utf-8") as fh:
            for line in fh:
                line = line.strip()
                if "=" in line and not line.startswith("#"):
                    k, v = line.split("=", 1)
                    data[k] = v.strip('"')
    except OSError:
        return "unknown"
    return data.get("PRETTY_NAME") or data.get("VERSION_ID") or "unknown"


def collect_host_metadata(
    resolution: str,
    duration_s: float,
    desktop: str,
    mode: str,
    net: int,
    label: str | None = None,
) -> dict[str, Any]:
    """Collect reproducible non-identifying test environment metadata."""
    meta: dict[str, Any] = {
        "ubuntu_version": read_ubuntu_version(),
        "kernel": platform.release(),
        "arch": platform.machine(),
        "cpu_count": os.cpu_count(),
        "resolution": resolution,
        "duration_s": duration_s,
        "desktop": desktop,
        "mode": mode,
        "net": bool(net),
    }
    if label:
        meta["label"] = label
    return meta


def _find_cgroup_dir(pid: int | None) -> str | None:
    if not pid or pid <= 0:
        return None
    try:
        with open(f"/proc/{pid}/cgroup", encoding="utf-8") as fh:
            for line in fh:
                if line.startswith("0::"):
                    rel = line[3:].strip().lstrip("/")
                    cand = os.path.join("/sys/fs/cgroup", rel)
                    if os.path.isdir(cand):
                        return cand
    except OSError:
        pass
    return None


def _read_cgroup_int(cg_dir: str | None, filename: str) -> int | None:
    if not cg_dir:
        return None
    path = os.path.join(cg_dir, filename)
    try:
        raw = open(path, encoding="utf-8").read().strip()
        return int(raw) if raw.isdigit() else None
    except OSError:
        return None


def _read_cgroup_cpu_usec(cg_dir: str | None) -> int | None:
    if not cg_dir:
        return None
    path = os.path.join(cg_dir, "cpu.stat")
    try:
        with open(path, encoding="utf-8") as fh:
            for line in fh:
                if line.startswith("usage_usec "):
                    return int(line.split()[1])
    except (OSError, ValueError, IndexError):
        pass
    return None


def _read_scope_pids(cg_dir: str | None) -> list[int]:
    if not cg_dir:
        return []
    path = os.path.join(cg_dir, "cgroup.procs")
    pids: list[int] = []
    try:
        for raw in open(path, encoding="utf-8").read().split():
            if raw.isdigit():
                pids.append(int(raw))
    except OSError:
        pass
    return pids


def _is_cinnamon_comm(comm: str) -> bool:
    return comm in _CINNAMON_COMMS or comm.startswith("csd-")


def _query_status(core_bin: str, iso_env: dict[str, str], rootfs_path: str) -> dict[str, Any]:
    res = subprocess.run(
        [core_bin, "status", "--json", "--rootfs", rootfs_path],
        env=iso_env,
        capture_output=True,
        text=True,
        timeout=8,
    )
    if res.returncode != 0:
        raise RuntimeError(f"safebox-core status failed: {res.stderr.strip()}")
    return json.loads(res.stdout)


def summarize_samples(values: list[float | int | None]) -> dict[str, float | int | None]:
    """Compute mean, median, p95, min, max without ever fabricating 0 for missing data."""
    clean = sorted(float(v) for v in values if v is not None)
    n = len(clean)
    if n == 0:
        return {"count": 0, "mean": None, "median": None, "p95": None, "min": None, "max": None}
    mean_v = sum(clean) / n
    mid = n // 2
    median_v = clean[mid] if (n % 2 == 1) else (clean[mid - 1] + clean[mid]) / 2.0
    if n >= 2:
        idx = 0.95 * (n - 1)
        lo = int(idx)
        hi = min(lo + 1, n - 1)
        frac = idx - lo
        p95_v: float | None = clean[lo] + frac * (clean[hi] - clean[lo])
    else:
        p95_v = None
    return {
        "count": n,
        "mean": round(mean_v, 4),
        "median": round(median_v, 4),
        "p95": round(p95_v, 4) if p95_v is not None else None,
        "min": round(clean[0], 4),
        "max": round(clean[-1], 4),
    }


def sample_live_session(
    core_bin: str,
    iso_env: dict[str, str],
    rootfs_path: str,
    duration_s: float,
    scenario: str,
) -> dict[str, Any]:
    """Sample RSS/PSS, cgroup memory/peak, and CPU% across a live isolated SafeBox session."""
    j1 = _query_status(core_bin, iso_env, rootfs_path)
    if not j1.get("running"):
        return {
            "scenario": scenario,
            "measured": False,
            "reason": "No active SafeBox session during sampling",
        }

    core_pid = j1.get("core_pid")
    xephyr_pid = j1.get("xephyr_pid")
    child_pid = j1.get("child_pid")
    cg_dir = _find_cgroup_dir(child_pid) or _find_cgroup_dir(core_pid)
    if cg_dir and not os.path.basename(cg_dir).startswith("safebox"):
        cg_dir = _find_cgroup_dir(child_pid)

    hz = os.sysconf("SC_CLK_TCK")
    scope_pids_0 = _read_scope_pids(cg_dir)
    proc_ticks_0 = {p: read_cpu_ticks(p) for p in scope_pids_0}
    c0 = read_cpu_ticks(core_pid)
    x0 = read_cpu_ticks(xephyr_pid)
    cg_cpu0 = j1.get("cpu_usage_usec")
    if cg_cpu0 is None:
        cg_cpu0 = _read_cgroup_cpu_usec(cg_dir)

    t0 = time.monotonic()
    time.sleep(max(0.2, duration_s))
    dt = time.monotonic() - t0

    j2 = _query_status(core_bin, iso_env, rootfs_path)
    c1 = read_cpu_ticks(core_pid)
    x1 = read_cpu_ticks(xephyr_pid)
    cg_cpu1 = j2.get("cpu_usage_usec")
    if cg_cpu1 is None:
        cg_cpu1 = _read_cgroup_cpu_usec(cg_dir)

    core_rss, core_pss = read_mem_kib(core_pid)
    xep_rss, xep_pss = read_mem_kib(xephyr_pid)
    core_cpu = ((c1 - c0) / hz) / dt * 100.0 if (c0 is not None and c1 is not None and dt > 0) else None
    xep_cpu = ((x1 - x0) / hz) / dt * 100.0 if (x0 is not None and x1 is not None and dt > 0) else None
    cg_cpu = (
        ((cg_cpu1 - cg_cpu0) / 1e6) / dt * 100.0
        if (cg_cpu0 is not None and cg_cpu1 is not None and dt > 0)
        else None
    )

    cg_cur = j2.get("memory_usage_bytes")
    if cg_cur is None:
        cg_cur = _read_cgroup_int(cg_dir, "memory.current")
    cg_peak = _read_cgroup_int(cg_dir, "memory.peak")

    scope_pids_1 = _read_scope_pids(cg_dir)
    scope_procs: list[dict[str, Any]] = []
    cin_rss_vals: list[int] = []
    cin_pss_vals: list[int] = []
    cin_count = 0
    total_rss_vals: list[int] = []
    total_pss_vals: list[int] = []

    for pid in scope_pids_1:
        try:
            comm = open(f"/proc/{pid}/comm", encoding="utf-8").read().strip()
        except OSError:
            continue
        r_kib, p_kib = read_mem_kib(pid)
        t_old = proc_ticks_0.get(pid)
        t_new = read_cpu_ticks(pid)
        p_cpu = (
            round(((t_new - t_old) / hz) / dt * 100.0, 4)
            if (t_old is not None and t_new is not None and dt > 0)
            else None
        )
        if r_kib is not None:
            total_rss_vals.append(r_kib)
        if p_kib is not None:
            total_pss_vals.append(p_kib)
        if _is_cinnamon_comm(comm):
            cin_count += 1
            if r_kib is not None:
                cin_rss_vals.append(r_kib)
            if p_kib is not None:
                cin_pss_vals.append(p_kib)
        scope_procs.append(
            {
                "pid": pid,
                "comm": comm,
                "rss_kib": r_kib,
                "pss_kib": p_kib,
                "cpu_percent": p_cpu,
            }
        )

    scope_procs.sort(key=lambda item: item["rss_kib"] or -1, reverse=True)

    return {
        "scenario": scenario,
        "measured": True,
        "running": bool(j2.get("running")),
        "health_state": j2.get("health_state"),
        "desktop": j2.get("desktop"),
        "sandbox_mode": j2.get("mode"),
        "duration_s": round(dt, 3),
        "core": {
            "pid": core_pid,
            "rss_kib": core_rss,
            "pss_kib": core_pss,
            "cpu_percent": round(core_cpu, 4) if core_cpu is not None else None,
        },
        "xephyr": {
            "pid": xephyr_pid,
            "rss_kib": xep_rss,
            "pss_kib": xep_pss,
            "cpu_percent": round(xep_cpu, 4) if xep_cpu is not None else None,
        },
        "cgroup": {
            "memory_current_bytes": cg_cur,
            "memory_peak_bytes": cg_peak,
            "cpu_percent": round(cg_cpu, 4) if cg_cpu is not None else None,
        },
        "cinnamon": {
            "process_count": cin_count,
            "rss_kib": sum(cin_rss_vals) if cin_rss_vals else None,
            "pss_kib": sum(cin_pss_vals) if cin_pss_vals else None,
        },
        "guest_totals": {
            "process_count": len(scope_procs),
            "rss_kib": sum(total_rss_vals) if total_rss_vals else None,
            "pss_kib": sum(total_pss_vals) if total_pss_vals else None,
        },
        "scope_processes": scope_procs[:25],
    }
