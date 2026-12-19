#!/usr/bin/env python3
"""Isolated 8-scenario live SafeBox benchmark runner (AŞAMA 4)."""

from __future__ import annotations

import argparse
import glob
import json
import os
import shutil
import signal
import subprocess
import sys
import tempfile
import time
from typing import Any

SCRIPT_DIR = os.path.dirname(os.path.abspath(__file__))
REPO_ROOT = os.path.abspath(os.path.join(SCRIPT_DIR, "..", ".."))
if SCRIPT_DIR not in sys.path:
    sys.path.insert(0, SCRIPT_DIR)

from bench_common import (  # noqa: E402
    build_isolated_env,
    collect_host_metadata,
    detect_active_user_session,
    find_free_display,
    read_cpu_ticks,
    read_mem_kib,
    resolve_core_bin,
    sample_live_session,
    sanitize_json,
    summarize_samples,
)


def _unmeasured(scenario: str, reason: str, **extra: Any) -> dict[str, Any]:
    out = {"scenario": scenario, "measured": False, "reason": reason}
    out.update(extra)
    return out


def _read_polling_contract(share_dir: str) -> dict[str, Any]:
    """Read adaptive polling intervals directly from safebox_gui_state.py."""
    state_py = os.path.join(share_dir, "safebox_gui_state.py")
    if not os.path.isfile(state_py):
        return {
            "checked": False,
            "reason": "safebox_gui_state.py not found in share_dir",
            "active_poll_interval_s": None,
            "idle_poll_interval_s": None,
        }
    active = None
    idle = None
    try:
        with open(state_py, encoding="utf-8") as fh:
            for line in fh:
                s = line.strip()
                if s.startswith("ACTIVE_POLL_INTERVAL_SECONDS ="):
                    active = int(s.split("=", 1)[1].strip())
                elif s.startswith("IDLE_POLL_INTERVAL_SECONDS ="):
                    idle = int(s.split("=", 1)[1].strip())
    except (OSError, ValueError):
        pass
    return {
        "checked": active is not None or idle is not None,
        "active_poll_interval_s": active,
        "idle_poll_interval_s": idle,
        "adaptive_verified": (active == 2 and idle is not None and idle > active),
    }


def _find_gui_pid(iso_dir: str, script_path: str) -> int | None:
    target_name = os.path.basename(script_path)
    marker = iso_dir.encode("utf-8")
    for pdir in glob.glob("/proc/[0-9]*"):
        try:
            comm = open(f"{pdir}/comm", encoding="utf-8").read().strip()
            cmd = open(f"{pdir}/cmdline", "rb").read().decode("utf-8", "ignore")
            environ_raw = open(f"{pdir}/environ", "rb").read()
            if comm.startswith("python") and target_name in cmd and marker in environ_raw:
                return int(os.path.basename(pdir))
        except OSError:
            continue
    return None


def _measure_gui_idle(
    gui_script: str,
    bin_dir: str | None,
    share_dir: str,
    resolution: str,
    duration_s: float,
    iso_dir: str,
    repeats: int = 5,
) -> dict[str, Any]:
    if not shutil.which("xvfb-run"):
        return _unmeasured("gui_idle", "xvfb-run is not installed")
    if not os.path.isfile(gui_script):
        return _unmeasured("gui_idle", f"GUI script not found: {gui_script}")

    gui_env = build_isolated_env(iso_dir, bin_dir=bin_dir, share_dir=share_dir)
    hz = os.sysconf("SC_CLK_TCK")
    polling = _read_polling_contract(share_dir)
    repeats = max(1, int(repeats))

    # Measure cold start (first launch) vs warm start (subsequent launches)
    activate_samples_ms: list[float | None] = []
    smoke_code = (
        "import os, sys, time, gi\n"
        "t0 = float(os.environ['SB_T0'])\n"
        "sys.path.insert(0, os.environ['SAFEBOX_SHARE_DIR'])\n"
        "gi.require_version('Gtk', '4.0'); gi.require_version('Adw', '1'); gi.require_version('Gdk', '4.0')\n"
        "from gi.repository import Gtk, Adw, GLib, Gdk, Gio\n"
        "import safebox_gui\n"
        "safebox_gui._GTK = (Gtk, Adw, GLib, Gdk)\n"
        "app = Adw.Application(application_id='com.winexe.safebox.BenchSuite', flags=Gio.ApplicationFlags.NON_UNIQUE)\n"
        "def on_act(a):\n"
        "    gui = safebox_gui.SafeBoxGUI(a)\n"
        "    gui.window.present()\n"
        "    print(f'GUI_READY_MS={(time.monotonic()-t0)*1000.0:.2f}', flush=True)\n"
        "    def finish():\n"
        "        gui.window.close()\n"
        "        a.quit()\n"
        "        return False\n"
        "    GLib.idle_add(finish)\n"
        "app.connect('activate', on_act)\n"
        "app.run([])\n"
    )
    for _ in range(repeats):
        act_env = gui_env.copy()
        act_env["SB_T0"] = str(time.monotonic())
        act_res = subprocess.run(
            ["xvfb-run", "-a", "-s", f"-screen 0 {resolution}x24", "python3", "-c", smoke_code],
            env=act_env,
            capture_output=True,
            text=True,
            timeout=30,
        )
        sample_ms: float | None = None
        for line in act_res.stdout.splitlines():
            if line.startswith("GUI_READY_MS="):
                sample_ms = float(line.split("=", 1)[1])
        activate_samples_ms.append(sample_ms)

    cold_activate_ms = activate_samples_ms[0] if activate_samples_ms else None
    warm_activate_stats = summarize_samples(activate_samples_ms[1:]) if len(activate_samples_ms) > 1 else None
    activate_stats = summarize_samples(activate_samples_ms)
    gui_activate_ms = activate_stats["median"]

    proc = subprocess.Popen(
        ["xvfb-run", "-a", "-s", f"-screen 0 {resolution}x24", "python3", gui_script],
        env=gui_env,
        stdout=subprocess.DEVNULL,
        stderr=subprocess.DEVNULL,
        start_new_session=True,
    )
    try:
        gui_pid = None
        for _ in range(120):
            time.sleep(0.05)
            gui_pid = _find_gui_pid(iso_dir, gui_script)
            if gui_pid:
                break
        if not gui_pid:
            return _unmeasured(
                "gui_idle",
                "Could not locate isolated safebox_gui.py process under Xvfb",
                gui_activate_ms=round(gui_activate_ms, 2) if gui_activate_ms is not None else None,
                cold_activate_ms=round(cold_activate_ms, 2) if cold_activate_ms is not None else None,
                warm_activate_stats=warm_activate_stats,
                polling=polling,
            )

        time.sleep(2.5)
        rss_samples: list[float | int | None] = []
        pss_samples: list[float | int | None] = []
        cpu_samples: list[float | None] = []
        total_dt = 0.0
        for _ in range(repeats):
            c0 = read_cpu_ticks(gui_pid)
            t0 = time.monotonic()
            time.sleep(max(0.5, duration_s))
            c1 = read_cpu_ticks(gui_pid)
            dt = time.monotonic() - t0
            total_dt += dt
            r_kib, p_kib = read_mem_kib(gui_pid)
            rss_samples.append(r_kib)
            pss_samples.append(p_kib)
            cpu_samples.append(
                round(((c1 - c0) / hz) / dt * 100.0, 4)
                if (c0 is not None and c1 is not None and dt > 0)
                else None
            )
        rss_stats = summarize_samples(rss_samples)
        pss_stats = summarize_samples(pss_samples)
        cpu_stats = summarize_samples(cpu_samples)
        rss_kib = int(round(rss_stats["median"])) if rss_stats["median"] is not None else None
        pss_kib = int(round(pss_stats["median"])) if pss_stats["median"] is not None else None
        cpu_pct = cpu_stats["median"]
        return {
            "scenario": "gui_idle",
            "measured": rss_kib is not None,
            "pid": gui_pid,
            "repeats": repeats,
            "duration_s": round(total_dt, 3),
            "per_sample_duration_s": round(total_dt / repeats, 3),
            "gui_activate_ms": round(gui_activate_ms, 2) if gui_activate_ms is not None else None,
            "cold_activate_ms": round(cold_activate_ms, 2) if cold_activate_ms is not None else None,
            "warm_activate_stats": warm_activate_stats,
            "activate_stats": activate_stats,
            "rss_kib": rss_kib,
            "pss_kib": pss_kib,
            "cpu_percent": cpu_pct,
            "stats": {
                "rss_kib": rss_stats,
                "pss_kib": pss_stats,
                "cpu_percent": cpu_stats,
            },
            "polling": polling,
        }
    finally:
        try:
            os.killpg(proc.pid, signal.SIGTERM)
        except OSError:
            proc.terminate()
        try:
            proc.wait(timeout=5)
        except subprocess.TimeoutExpired:
            try:
                os.killpg(proc.pid, signal.SIGKILL)
            except OSError:
                proc.kill()
            proc.wait()


def _find_guest_session_info(
    core_bin: str, iso_env: dict[str, str], rootfs_path: str
) -> tuple[int | None, str | None, str | None]:
    """Return (session_pid, DBUS_SESSION_BUS_ADDRESS, cgroup_dir) inside sandbox."""
    st = subprocess.run(
        [core_bin, "status", "--json", "--rootfs", rootfs_path],
        env=iso_env,
        capture_output=True,
        text=True,
        timeout=5,
    )
    if st.returncode != 0:
        return None, None, None
    data = json.loads(st.stdout)
    child_pid = data.get("child_pid")
    if not child_pid:
        return None, None, None

    cg_dir = None
    pids_to_scan = [child_pid]
    try:
        with open(f"/proc/{child_pid}/cgroup", encoding="utf-8") as fh:
            for line in fh:
                if line.startswith("0::"):
                    cand = os.path.join("/sys/fs/cgroup", line[3:].strip().lstrip("/"))
                    if os.path.isdir(cand):
                        cg_dir = cand
                    pfile = os.path.join(cand, "cgroup.procs")
                    if os.path.isfile(pfile):
                        pids_to_scan = [int(x) for x in open(pfile, encoding="utf-8").read().split() if x.isdigit()]
    except OSError:
        pass

    chosen_pid = None
    guest_dbus = None
    for pid in pids_to_scan:
        try:
            comm = open(f"/proc/{pid}/comm", encoding="utf-8").read().strip()
            if comm.startswith("cinnamon-sessio") or comm == "openbox":
                chosen_pid = pid
                env_raw = open(f"/proc/{pid}/environ", "rb").read()
                for entry in env_raw.split(b"\0"):
                    if entry.startswith(b"DBUS_SESSION_BUS_ADDRESS="):
                        val = entry.split(b"=", 1)[1].decode("utf-8", "ignore")
                        if val and "at-spi" not in val:
                            guest_dbus = val
                            break
                if guest_dbus:
                    break
        except OSError:
            continue
    if guest_dbus is None:
        for pid in pids_to_scan:
            try:
                env_raw = open(f"/proc/{pid}/environ", "rb").read()
                for entry in env_raw.split(b"\0"):
                    if entry.startswith(b"DBUS_SESSION_BUS_ADDRESS="):
                        val = entry.split(b"=", 1)[1].decode("utf-8", "ignore")
                        if val and "at-spi" not in val and "/tmp/dbus-" in val:
                            guest_dbus = val
                            break
                if guest_dbus:
                    break
            except OSError:
                continue
    return chosen_pid or child_pid, guest_dbus, cg_dir


def _nsenter_cmd_prefix(session_pid: int) -> list[str] | None:
    """Find a working nsenter prefix (unprivileged first, passwordless sudo fallback)."""
    if not shutil.which("nsenter"):
        return None
    unpriv = [
        "nsenter",
        "--preserve-credentials",
        "-U",
        "-m",
        "-p",
        "-u",
        "-n",
        "-t",
        str(session_pid),
    ]
    probe = subprocess.run([*unpriv, "true"], capture_output=True, timeout=5)
    if probe.returncode == 0:
        return unpriv
    if shutil.which("sudo"):
        sudo_cmd = [
            "sudo",
            "-n",
            "nsenter",
            "--setuid",
            "1000",
            "--setgid",
            "1000",
            "-m",
            "-U",
            "-p",
            "-u",
            "-n",
            "-t",
            str(session_pid),
        ]
        probe_sudo = subprocess.run([*sudo_cmd, "true"], capture_output=True, timeout=5)
        if probe_sudo.returncode == 0:
            return sudo_cmd
    return None


def _run_in_guest(
    prefix: list[str],
    guest_dbus: str | None,
    cg_dir: str | None,
    shell_cmd: str,
) -> subprocess.Popen[str]:
    """Launch an app inside the guest namespaces AND inside safebox-app.scope cgroup."""
    env_args = [
        "env",
        "HOME=/home/safebox",
        "USER=safebox",
        "DISPLAY=:10",
        "XDG_RUNTIME_DIR=/run/user/1000",
        "PATH=/home/safebox/.local/bin:/usr/local/bin:/usr/bin:/bin",
        "LANG=tr_TR.UTF-8",
        "LIBGL_ALWAYS_SOFTWARE=1",
        "GSK_RENDERER=cairo",
        "GTK_ENABLE_ANIMATIONS=0",
    ]
    if guest_dbus:
        env_args.append(f"DBUS_SESSION_BUS_ADDRESS={guest_dbus}")

    inner = [*prefix, *env_args, "bash", "-c", shell_cmd]
    # Place the launched process directly inside safebox-app.scope so cgroup memory/CPU capture it accurately.
    if cg_dir and os.path.isfile(os.path.join(cg_dir, "cgroup.procs")):
        procs_file = os.path.join(cg_dir, "cgroup.procs")
        if prefix[0] == "sudo":
            # sudo -n sh -c 'echo $$ > procs; exec nsenter ...' (without double sudo)
            ns_tail = prefix[2:]
            cmd = [
                "sudo",
                "-n",
                "sh",
                "-c",
                'echo "$$" > "$1" 2>/dev/null || true; shift; exec "$@"',
                "sh",
                procs_file,
                *ns_tail,
                *env_args,
                "bash",
                "-c",
                shell_cmd,
            ]
        else:
            cmd = [
                "sh",
                "-c",
                'echo "$$" > "$1" 2>/dev/null || true; shift; exec "$@"',
                "sh",
                procs_file,
                *inner,
            ]
    else:
        cmd = inner
    return subprocess.Popen(cmd, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL, start_new_session=True)


def _list_scope_pids(cg_dir: str | None) -> list[int]:
    if not cg_dir:
        return []
    pfile = os.path.join(cg_dir, "cgroup.procs")
    try:
        return [int(x) for x in open(pfile, encoding="utf-8").read().split() if x.isdigit()]
    except OSError:
        return []


def _find_scope_apps(cg_dir: str | None, comm_prefixes: list[str], baseline_pids: set[int]) -> list[tuple[int, str]]:
    """Inspect exact /proc/<pid>/comm inside cgroup.procs (zero pgrep self-matching)."""
    matches: list[tuple[int, str]] = []
    for pid in _list_scope_pids(cg_dir):
        if pid in baseline_pids:
            continue
        try:
            comm = open(f"/proc/{pid}/comm", encoding="utf-8").read().strip()
        except OSError:
            continue
        if any(comm == p or comm.startswith(p) for p in comm_prefixes):
            matches.append((pid, comm))
    return matches


def _kill_new_scope_pids(cg_dir: str | None, baseline_pids: set[int]) -> None:
    """Terminate only newly spawned app PIDs inside cgroup (never touches Cinnamon/CSD/DBus/bwrap)."""
    protected_comms = {
        "bwrap",
        "cinnamon",
        "cinnamon2d",
        "cinnamon-sessio",
        "cinnamon-screen",
        "cinnamon-killer",
        "nemo-desktop",
        "dbus-daemon",
        "dbus-run-sessio",
        "at-spi-bus-laun",
        "at-spi2-registr",
    }
    to_kill: list[int] = []
    for pid in _list_scope_pids(cg_dir):
        if pid in baseline_pids:
            continue
        try:
            comm = open(f"/proc/{pid}/comm", encoding="utf-8").read().strip()
        except OSError:
            continue
        if comm in protected_comms or comm.startswith("csd-"):
            continue
        to_kill.append(pid)

    for pid in to_kill:
        try:
            os.kill(pid, signal.SIGTERM)
        except OSError:
            pass
    if to_kill:
        time.sleep(0.8)
        for pid in to_kill:
            if os.path.exists(f"/proc/{pid}"):
                try:
                    os.kill(pid, signal.SIGKILL)
                except OSError:
                    pass


def _verify_heartbeat(iso_dir: str) -> dict[str, Any]:
    eng_hb = os.path.join(iso_dir, "run/safebox/safebox-heartbeat")
    desk_hb = os.path.join(iso_dir, "run/safebox/safebox-desktop-heartbeat")
    try:
        e0 = os.path.getmtime(eng_hb)
    except OSError:
        e0 = None
    try:
        d0 = os.path.getmtime(desk_hb)
    except OSError:
        d0 = None
    time.sleep(2.6)
    try:
        e1 = os.path.getmtime(eng_hb)
    except OSError:
        e1 = None
    try:
        d1 = os.path.getmtime(desk_hb)
    except OSError:
        d1 = None
    return {
        "engine_heartbeat_exists": e0 is not None and e1 is not None,
        "engine_heartbeat_advanced": (e0 is not None and e1 is not None and e1 > e0),
        "desktop_heartbeat_exists": d0 is not None and d1 is not None,
        "desktop_heartbeat_advanced": (d0 is not None and d1 is not None and d1 > d0),
    }


def _count_leftover_processes(core_pid: int | None, xephyr_pid: int | None) -> int:
    count = 0
    for pid in (core_pid, xephyr_pid):
        if pid and pid > 0 and os.path.exists(f"/proc/{pid}"):
            count += 1
    return count


def main() -> int:
    parser = argparse.ArgumentParser(description="SafeBox 8-scenario isolated benchmark runner")
    parser.add_argument("--rootfs", default="/var/lib/safebox/rootfs")
    parser.add_argument("--mode", choices=("rootfs", "host"), default="rootfs")
    parser.add_argument("--desktop", choices=("cinnamon", "auto", "openbox"), default="cinnamon")
    parser.add_argument("--resolution", default="1280x800")
    parser.add_argument("--duration", type=float, default=30.0)
    parser.add_argument("--repeats", type=int, default=5)
    parser.add_argument("--settle", type=float, default=5.0)
    parser.add_argument("--net", type=int, choices=(0, 1), default=0)
    parser.add_argument("--core-bin", default=None)
    parser.add_argument("--gui-script", default=None)
    parser.add_argument("--share-dir", default=None)
    parser.add_argument("--label", default=None)
    parser.add_argument("--json-out", required=True)
    args = parser.parse_args()

    core_bin = resolve_core_bin(REPO_ROOT, args.core_bin)
    bin_dir = os.path.dirname(core_bin)
    share_dir = args.share_dir or os.path.join(REPO_ROOT, "usr/share/safebox")
    gui_script = args.gui_script or os.path.join(share_dir, "safebox_gui.py")

    metadata = collect_host_metadata(
        resolution=args.resolution,
        duration_s=args.duration,
        desktop=args.desktop,
        mode=args.mode,
        net=args.net,
        label=args.label,
    )
    metadata["repeats"] = max(1, int(args.repeats))
    scenarios: dict[str, Any] = {}
    heartbeat_check: dict[str, Any] = {"checked": False}
    iso_dir = tempfile.mkdtemp(prefix="sb_bench_suite_")
    iso_gui_dir = tempfile.mkdtemp(prefix="sb_bench_gui_")

    try:
        # 1. GUI Idle (completely isolated HOME/XDG; safe even if a user session exists)
        print("[BENCH] 1/8 Measuring gui_idle...", flush=True)
        scenarios["gui_idle"] = _measure_gui_idle(
            gui_script=gui_script,
            bin_dir=bin_dir,
            share_dir=share_dir,
            resolution=args.resolution,
            duration_s=args.duration,
            iso_dir=iso_gui_dir,
            repeats=args.repeats,
        )

        # Safety guard before starting any live sandbox session
        active, active_reason = detect_active_user_session(core_bin)
        if active:
            reason = f"Active SafeBox session detected ({active_reason}); skipped to protect open session"
            print(f"[INFO] {reason}", flush=True)
            for name in (
                "cinnamon_boot",
                "cinnamon_idle",
                "nemo_open",
                "epiphany_open",
                "terminal_open",
                "multi_app",
                "shutdown",
            ):
                scenarios[name] = _unmeasured(name, reason)
        elif not shutil.which("Xvfb"):
            reason = "Xvfb is not installed"
            for name in (
                "cinnamon_boot",
                "cinnamon_idle",
                "nemo_open",
                "epiphany_open",
                "terminal_open",
                "multi_app",
                "shutdown",
            ):
                scenarios[name] = _unmeasured(name, reason)
        elif not os.access("/tmp/.X11-unix", os.W_OK):
            reason = "/tmp/.X11-unix is read-only or not writable in this environment"
            for name in (
                "cinnamon_boot",
                "cinnamon_idle",
                "nemo_open",
                "epiphany_open",
                "terminal_open",
                "multi_app",
                "shutdown",
            ):
                scenarios[name] = _unmeasured(name, reason)
        elif args.mode == "rootfs" and not os.path.isfile(os.path.join(args.rootfs, ".safebox-rootfs-complete")):
            reason = f"RootFS not ready at {args.rootfs}"
            for name in (
                "cinnamon_boot",
                "cinnamon_idle",
                "nemo_open",
                "epiphany_open",
                "terminal_open",
                "multi_app",
                "shutdown",
            ):
                scenarios[name] = _unmeasured(name, reason)
        else:
            iso_env = build_isolated_env(iso_dir, bin_dir=bin_dir, share_dir=share_dir)
            display = find_free_display(60, 99)
            iso_env["DISPLAY"] = display
            iso_env["SAFEBOX_LANG"] = "tr_TR.UTF-8"
            log_path = os.path.join(iso_dir, ".local/share/safebox/safebox-engine.log")
            xvfb = subprocess.Popen(
                ["Xvfb", display, "-screen", "0", f"{args.resolution}x24", "-nolisten", "tcp"],
                stdout=subprocess.DEVNULL,
                stderr=subprocess.DEVNULL,
            )
            core: subprocess.Popen[bytes] | None = None
            core_pid_seen: int | None = None
            xephyr_pid_seen: int | None = None
            try:
                time.sleep(0.5)
                print(f"[BENCH] 2/8 Launching isolated {args.mode}/{args.desktop} session on {display}...", flush=True)
                t_start = time.monotonic()
                core = subprocess.Popen(
                    [
                        core_bin,
                        "--mode",
                        args.mode,
                        "--desktop",
                        args.desktop,
                        "--rootfs",
                        args.rootfs,
                        "--share-dir",
                        share_dir,
                        "2",
                        "2",
                        args.resolution,
                        "0",
                        "0",
                        str(args.net),
                        "1",
                    ],
                    env=iso_env,
                    stdout=subprocess.DEVNULL,
                    stderr=subprocess.DEVNULL,
                    start_new_session=True,
                )
                xephyr_ms: float | None = None
                session_ready_ms: float | None = None
                cinnamon_ready_ms: float | None = None
                last_status: dict[str, Any] = {}
                for _ in range(400):
                    if core.poll() is not None:
                        break
                    time.sleep(0.05)
                    if xephyr_ms is None and os.path.exists(log_path):
                        txt = open(log_path, encoding="utf-8", errors="ignore").read()
                        if "Xephyr hazır" in txt or "Xephyr soketi hazır" in txt:
                            xephyr_ms = (time.monotonic() - t_start) * 1000.0
                    st = subprocess.run(
                        [core_bin, "status", "--json", "--rootfs", args.rootfs],
                        env=iso_env,
                        capture_output=True,
                        text=True,
                        timeout=5,
                    )
                    if st.returncode == 0 and st.stdout.strip():
                        last_status = json.loads(st.stdout)
                        core_pid_seen = last_status.get("core_pid") or core_pid_seen
                        xephyr_pid_seen = last_status.get("xephyr_pid") or xephyr_pid_seen
                        if session_ready_ms is None and last_status.get("health_state") == "healthy":
                            session_ready_ms = (time.monotonic() - t_start) * 1000.0
                        if session_ready_ms is not None and cinnamon_ready_ms is None:
                            child_p = last_status.get("child_pid")
                            if args.desktop == "cinnamon" and child_p:
                                try:
                                    cg_raw = open(f"/proc/{child_p}/cgroup", encoding="utf-8").read()
                                    for line in cg_raw.splitlines():
                                        if line.startswith("0::"):
                                            pfile = os.path.join(
                                                "/sys/fs/cgroup", line[3:].strip().lstrip("/"), "cgroup.procs"
                                            )
                                            for rp in open(pfile, encoding="utf-8").read().split():
                                                cpath = f"/proc/{rp}/comm"
                                                if os.path.exists(cpath) and open(cpath).read().strip() == "cinnamon":
                                                    cinnamon_ready_ms = (time.monotonic() - t_start) * 1000.0
                                                    break
                                except OSError:
                                    pass
                            else:
                                cinnamon_ready_ms = session_ready_ms
                        if session_ready_ms is not None and (
                            args.desktop != "cinnamon" or cinnamon_ready_ms is not None
                        ):
                            break

                if session_ready_ms is None:
                    err_tail = ""
                    if os.path.exists(log_path):
                        lines = open(log_path, encoding="utf-8", errors="ignore").read().splitlines()
                        err_tail = " | ".join(lines[-5:])
                    reason = f"Session failed to reach healthy state (exit={core.poll()}): {err_tail}"
                    print(f"[ERROR] {reason}", flush=True)
                    for name in (
                        "cinnamon_boot",
                        "cinnamon_idle",
                        "nemo_open",
                        "epiphany_open",
                        "terminal_open",
                        "multi_app",
                        "shutdown",
                    ):
                        scenarios[name] = _unmeasured(name, reason)
                else:
                    # Record cinnamon_boot immediately after healthy/cinnamon ready
                    boot_sample = sample_live_session(core_bin, iso_env, args.rootfs, 2.0, "cinnamon_boot")
                    boot_sample["xephyr_ready_ms"] = round(xephyr_ms, 2) if xephyr_ms is not None else None
                    boot_sample["session_ready_ms"] = round(session_ready_ms, 2)
                    boot_sample["cinnamon_ready_ms"] = (
                        round(cinnamon_ready_ms, 2) if cinnamon_ready_ms is not None else None
                    )
                    scenarios["cinnamon_boot"] = boot_sample

                    # Verify 2-second engine heartbeat stays alive
                    heartbeat_check = {"checked": True, **_verify_heartbeat(iso_dir)}

                    # 3. Cinnamon Idle
                    print(f"[BENCH] 3/8 Settling {args.settle:.1f}s & measuring cinnamon_idle...", flush=True)
                    if args.settle > 0:
                        time.sleep(args.settle)
                    scenarios["cinnamon_idle"] = sample_live_session(
                        core_bin, iso_env, args.rootfs, args.duration, "cinnamon_idle"
                    )

                    # Guest namespace launcher for scenarios 4-7
                    sess_pid, guest_dbus, cg_dir = _find_guest_session_info(core_bin, iso_env, args.rootfs)
                    ns_prefix = _nsenter_cmd_prefix(sess_pid) if sess_pid else None
                    baseline_pids = set(_list_scope_pids(cg_dir))

                    if not ns_prefix:
                        reason = "nsenter access unavailable for launching apps inside guest namespace"
                        print(f"[WARN] {reason}", flush=True)
                        for name in ("nemo_open", "epiphany_open", "terminal_open", "multi_app"):
                            scenarios[name] = _unmeasured(name, reason)
                    else:
                        # 4. Nemo open
                        print("[BENCH] 4/8 Measuring nemo_open...", flush=True)
                        _run_in_guest(ns_prefix, guest_dbus, cg_dir, "exec nemo /home/safebox")
                        time.sleep(2.5)
                        alive_nemo = _find_scope_apps(cg_dir, ["nemo"], baseline_pids)
                        if alive_nemo:
                            nemo_s = sample_live_session(core_bin, iso_env, args.rootfs, args.duration, "nemo_open")
                            nemo_s["apps_alive"] = sorted({c for _, c in alive_nemo})
                            scenarios["nemo_open"] = nemo_s
                        else:
                            scenarios["nemo_open"] = _unmeasured("nemo_open", "Nemo did not stay running inside scope")
                        _kill_new_scope_pids(cg_dir, baseline_pids)
                        time.sleep(1.0)

                        # 5. Epiphany open
                        print("[BENCH] 5/8 Measuring epiphany_open...", flush=True)
                        epi_url = "http://example.com" if args.net else "data:text/html,<h1>SafeBox%20Benchmark</h1>"
                        _run_in_guest(
                            ns_prefix,
                            guest_dbus,
                            cg_dir,
                            f"exec epiphany '{epi_url}'",
                        )
                        time.sleep(3.5)
                        alive_epi = _find_scope_apps(cg_dir, ["epiphany", "WebKit"], baseline_pids)
                        if alive_epi:
                            epi_s = sample_live_session(
                                core_bin, iso_env, args.rootfs, args.duration, "epiphany_open"
                            )
                            epi_s["apps_alive"] = sorted({c for _, c in alive_epi})
                            scenarios["epiphany_open"] = epi_s
                        else:
                            scenarios["epiphany_open"] = _unmeasured(
                                "epiphany_open", "Epiphany exited before sampling completed"
                            )
                        _kill_new_scope_pids(cg_dir, baseline_pids)
                        time.sleep(1.0)

                        # 6. GNOME Terminal open
                        print("[BENCH] 6/8 Measuring terminal_open...", flush=True)
                        _run_in_guest(
                            ns_prefix,
                            guest_dbus,
                            cg_dir,
                            "exec gnome-terminal --wait -- bash -c 'echo SAFEBOX_BENCH_TERM; sleep 60'",
                        )
                        time.sleep(2.5)
                        alive_term = _find_scope_apps(cg_dir, ["gnome-terminal"], baseline_pids)
                        if alive_term:
                            term_s = sample_live_session(
                                core_bin, iso_env, args.rootfs, args.duration, "terminal_open"
                            )
                            term_s["apps_alive"] = sorted({c for _, c in alive_term})
                            scenarios["terminal_open"] = term_s
                        else:
                            scenarios["terminal_open"] = _unmeasured(
                                "terminal_open", "GNOME Terminal did not stay running inside scope"
                            )
                        _kill_new_scope_pids(cg_dir, baseline_pids)
                        time.sleep(1.0)

                        # 7. Multi-app open
                        print("[BENCH] 7/8 Measuring multi_app...", flush=True)
                        _run_in_guest(ns_prefix, guest_dbus, cg_dir, "exec nemo /home/safebox")
                        _run_in_guest(
                            ns_prefix,
                            guest_dbus,
                            cg_dir,
                            "exec gnome-terminal --wait -- bash -c 'sleep 60'",
                        )
                        _run_in_guest(ns_prefix, guest_dbus, cg_dir, "exec gedit")
                        _run_in_guest(ns_prefix, guest_dbus, cg_dir, "exec gnome-system-monitor")
                        _run_in_guest(ns_prefix, guest_dbus, cg_dir, f"exec epiphany '{epi_url}'")
                        time.sleep(4.5)
                        alive_multi = _find_scope_apps(
                            cg_dir,
                            ["nemo", "gnome-terminal", "gedit", "gnome-system-mo", "epiphany", "WebKit"],
                            baseline_pids,
                        )
                        if alive_multi:
                            multi_s = sample_live_session(core_bin, iso_env, args.rootfs, args.duration, "multi_app")
                            multi_s["apps_alive"] = sorted({c for _, c in alive_multi})
                            scenarios["multi_app"] = multi_s
                        else:
                            scenarios["multi_app"] = _unmeasured("multi_app", "No guest apps stayed running inside scope")
                        _kill_new_scope_pids(cg_dir, baseline_pids)
                        time.sleep(1.0)

                    # 8. Shutdown
                    print("[BENCH] 8/8 Measuring shutdown...", flush=True)
                    pre_stop = sample_live_session(core_bin, iso_env, args.rootfs, 0.5, "pre_stop")
                    t_stop = time.monotonic()
                    stop_res = subprocess.run([core_bin, "stop"], env=iso_env, capture_output=True, text=True, timeout=15)
                    try:
                        core.wait(timeout=12)
                    except subprocess.TimeoutExpired:
                        core.kill()
                        core.wait()
                    shutdown_ms = (time.monotonic() - t_stop) * 1000.0
                    time.sleep(0.5)
                    leftover = _count_leftover_processes(core_pid_seen, xephyr_pid_seen)
                    scenarios["shutdown"] = {
                        "scenario": "shutdown",
                        "measured": True,
                        "stop_exit_code": stop_res.returncode,
                        "shutdown_ms": round(shutdown_ms, 2),
                        "leftover_processes": leftover,
                        "pre_stop_cgroup_memory_current_bytes": pre_stop.get("cgroup", {}).get("memory_current_bytes"),
                        "pre_stop_cgroup_memory_peak_bytes": pre_stop.get("cgroup", {}).get("memory_peak_bytes"),
                    }
            finally:
                if core is not None and core.poll() is None:
                    try:
                        subprocess.run([core_bin, "stop"], env=iso_env, capture_output=True, timeout=8)
                    except (OSError, subprocess.SubprocessError):
                        pass
                    try:
                        core.wait(timeout=5)
                    except subprocess.TimeoutExpired:
                        core.kill()
                        core.wait()
                xvfb.terminate()
                try:
                    xvfb.wait(timeout=5)
                except subprocess.TimeoutExpired:
                    xvfb.kill()
                    xvfb.wait()
    finally:
        shutil.rmtree(iso_dir, ignore_errors=True)
        shutil.rmtree(iso_gui_dir, ignore_errors=True)

    payload = sanitize_json(
        {
            "metadata": metadata,
            "heartbeat_check": heartbeat_check,
            "scenarios": scenarios,
        },
        repo_root=REPO_ROOT,
        tmp_root=iso_dir,
    )
    os.makedirs(os.path.dirname(os.path.abspath(args.json_out)), exist_ok=True)
    with open(args.json_out, "w", encoding="utf-8") as fh:
        json.dump(payload, fh, indent=2)
    print(f"[BENCH] Saved 8-scenario report to {args.json_out}", flush=True)
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
