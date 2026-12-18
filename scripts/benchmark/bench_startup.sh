#!/usr/bin/env bash
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
REPO_ROOT="$(cd "${SCRIPT_DIR}/../.." && pwd)"

LAUNCH_SESSION=0
SESSION_MODE="host"
SESSION_DESKTOP="auto"
ROOTFS_PATH="/var/lib/safebox/rootfs"
JSON_OUT=""

usage() {
    cat << 'EOF'
Usage: bench_startup.sh [OPTIONS]
  --rootfs <PATH>             RootFS path to verify readiness (default: /var/lib/safebox/rootfs)
  --launch-session            Attempt isolated sandbox session startup timing (requires writable /tmp/.X11-unix)
  --mode <host|rootfs>        Session mode when --launch-session is set (default: host)
  --desktop <NAME>            Desktop when --launch-session is set (default: auto)
  --json <FILE>               Write JSON results to FILE
  -h, --help                  Show this help message
EOF
}

while [ "$#" -gt 0 ]; do
    case "$1" in
        --rootfs)
            ROOTFS_PATH="${2:?--rootfs requires a path}"
            shift 2
            ;;
        --launch-session)
            LAUNCH_SESSION=1
            shift
            ;;
        --mode)
            SESSION_MODE="${2:?--mode requires host|rootfs}"
            shift 2
            ;;
        --desktop)
            SESSION_DESKTOP="${2:?--desktop requires a desktop}"
            shift 2
            ;;
        --json)
            JSON_OUT="${2:?--json requires a file path}"
            shift 2
            ;;
        -h|--help)
            usage
            exit 0
            ;;
        *)
            printf 'Unknown option: %s\n' "$1" >&2
            usage >&2
            exit 2
            ;;
    esac
done

CORE_BIN=""
if [ -x "${REPO_ROOT}/target/release/safebox-core" ]; then
    CORE_BIN="${REPO_ROOT}/target/release/safebox-core"
elif command -v safebox-core >/dev/null 2>&1; then
    CORE_BIN="$(command -v safebox-core)"
else
    printf '[ERROR] safebox-core binary not found.\n' >&2
    exit 1
fi

python3 - "$REPO_ROOT" "$CORE_BIN" "$ROOTFS_PATH" "$LAUNCH_SESSION" "$SESSION_MODE" "$SESSION_DESKTOP" "$JSON_OUT" << 'PY'
import json
import os
import shutil
import statistics
import subprocess
import sys
import tempfile
import time

repo_root, core_bin, rootfs_path, launch_s, sess_mode, sess_desktop, json_out = (
    sys.argv[1],
    sys.argv[2],
    sys.argv[3],
    sys.argv[4] == "1",
    sys.argv[5],
    sys.argv[6],
    sys.argv[7],
)

# 1. Measure safebox-core status --json latency (5 iterations, isolated XDG_RUNTIME_DIR)
td = tempfile.mkdtemp(prefix="sb_bench_startup_")
try:
    iso_env = os.environ.copy()
    iso_env["HOME"] = td
    iso_env["XDG_CONFIG_HOME"] = os.path.join(td, "config")
    iso_env["XDG_RUNTIME_DIR"] = os.path.join(td, "run")
    os.makedirs(iso_env["XDG_RUNTIME_DIR"], mode=0o700, exist_ok=True)

    status_latencies_ms = []
    rootfs_ok = False
    host_mode_ok = False
    for _ in range(5):
        t0 = time.monotonic()
        res = subprocess.run(
            [core_bin, "status", "--json", "--rootfs", rootfs_path],
            env=iso_env,
            capture_output=True,
            text=True,
            check=True,
        )
        status_latencies_ms.append((time.monotonic() - t0) * 1000.0)
        parsed = json.loads(res.stdout)
        rootfs_ok = bool(parsed.get("rootfs_ok"))
        host_mode_ok = bool(parsed.get("host_mode_ok"))

    # 2. Measure isolated SafeBox GUI launch-to-window readiness via smoke check
    gui_env = iso_env.copy()
    gui_env.pop("WAYLAND_DISPLAY", None)
    gui_env["NO_AT_BRIDGE"] = "1"
    gui_env["GSK_RENDERER"] = "cairo"
    gui_env["GDK_BACKEND"] = "x11"
    gui_env["GTK_USE_PORTAL"] = "0"
    gui_env["SAFEBOX_SHARE_DIR"] = os.path.join(repo_root, "usr/share/safebox")
    if os.path.isdir(os.path.join(repo_root, "target/release")):
        gui_env["SAFEBOX_BIN_DIR"] = os.path.join(repo_root, "target/release")

    gui_ready_ms = None
    smoke_code = (
        "import os, sys, time, gi\n"
        "t0 = float(os.environ['SB_T0'])\n"
        "sys.path.insert(0, os.path.join(os.environ['SAFEBOX_SHARE_DIR']))\n"
        "gi.require_version('Gtk', '4.0'); gi.require_version('Adw', '1'); gi.require_version('Gdk', '4.0')\n"
        "from gi.repository import Gtk, Adw, GLib, Gdk, Gio\n"
        "import safebox_gui\n"
        "safebox_gui._GTK = (Gtk, Adw, GLib, Gdk)\n"
        "app = Adw.Application(application_id='com.winexe.safebox.BenchStartup', flags=Gio.ApplicationFlags.NON_UNIQUE)\n"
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
    gui_env["SB_T0"] = str(time.monotonic())
    gui_res = subprocess.run(
        ["xvfb-run", "-a", "-s", "-screen 0 1280x800x24", "python3", "-c", smoke_code],
        env=gui_env,
        capture_output=True,
        text=True,
    )
    for line in gui_res.stdout.splitlines():
        if line.startswith("GUI_READY_MS="):
            gui_ready_ms = float(line.split("=", 1)[1])

    session_timing = {
        "attempted": launch_s,
        "measured": False,
        "reason": "Not requested (--launch-session not passed)",
    }

    if launch_s:
        if not os.access("/tmp/.X11-unix", os.W_OK):
            session_timing = {
                "attempted": True,
                "measured": False,
                "reason": "/tmp/.X11-unix is read-only or not writable in this environment",
            }
        elif sess_mode == "rootfs" and not rootfs_ok:
            session_timing = {
                "attempted": True,
                "measured": False,
                "reason": f"RootFS not ready at {rootfs_path}",
            }
        else:
            sess_env = os.environ.copy()
            sess_env.pop("WAYLAND_DISPLAY", None)
            sess_env["HOME"] = td
            xvfb = subprocess.Popen(
                ["Xvfb", ":93", "-screen", "0", "1280x800x24"],
                stdout=subprocess.DEVNULL,
                stderr=subprocess.DEVNULL,
            )
            time.sleep(0.4)
            try:
                sess_env["DISPLAY"] = ":93"
                log_path = os.path.join(td, ".local/share/safebox/safebox-engine.log")
                t_start = time.monotonic()
                core = subprocess.Popen(
                    [
                        core_bin,
                        "--mode",
                        sess_mode,
                        "--desktop",
                        sess_desktop,
                        "--rootfs",
                        rootfs_path,
                        "--share-dir",
                        os.path.join(repo_root, "usr/share/safebox"),
                        "2",
                        "2",
                        "1280x800",
                        "0",
                        "0",
                        "0",
                        "1",
                    ],
                    env=sess_env,
                    stdout=subprocess.DEVNULL,
                    stderr=subprocess.DEVNULL,
                )
                xephyr_ms = None
                healthy_ms = None
                for _ in range(300):
                    if core.poll() is not None:
                        break
                    time.sleep(0.05)
                    if xephyr_ms is None and os.path.exists(log_path):
                        txt = open(log_path, encoding="utf-8", errors="ignore").read()
                        if "Xephyr hazır" in txt or "Xephyr soketi hazır" in txt:
                            xephyr_ms = (time.monotonic() - t_start) * 1000.0
                    st = subprocess.run(
                        [core_bin, "status", "--json", "--rootfs", rootfs_path],
                        env=sess_env,
                        capture_output=True,
                        text=True,
                    )
                    if '"health_state": "healthy"' in st.stdout:
                        healthy_ms = (time.monotonic() - t_start) * 1000.0
                        break
                subprocess.run([core_bin, "stop"], env=sess_env, capture_output=True)
                try:
                    core.wait(timeout=8)
                except subprocess.TimeoutExpired:
                    core.kill()
                    core.wait()
                session_timing = {
                    "attempted": True,
                    "measured": healthy_ms is not None,
                    "mode": sess_mode,
                    "desktop": sess_desktop,
                    "xephyr_ready_ms": round(xephyr_ms, 2) if xephyr_ms is not None else None,
                    "session_ready_ms": round(healthy_ms, 2) if healthy_ms is not None else None,
                    "reason": None if healthy_ms is not None else "Session exited or timed out before reaching healthy state",
                }
            finally:
                xvfb.terminate()
                xvfb.wait()

    status_median = statistics.median(status_latencies_ms)
    print("=== SafeBox Startup Latency Benchmark ===")
    print(f"RootFS ready ({rootfs_path}): {rootfs_ok}")
    print(f"Host mode ready                  : {host_mode_ok}")
    print(f"safebox-core status --json median: {status_median:.2f} ms (5 runs)")
    print(f"GUI launch-to-activate           : {gui_ready_ms:.2f} ms" if gui_ready_ms is not None else "GUI launch-to-activate           : N/A")
    if session_timing["attempted"]:
        if session_timing["measured"]:
            print(f"Xephyr ready                     : {session_timing['xephyr_ready_ms']:.2f} ms")
            print(f"Session healthy                  : {session_timing['session_ready_ms']:.2f} ms")
        else:
            print(f"Session launch                   : not measured ({session_timing['reason']})")

    if json_out:
        with open(json_out, "w", encoding="utf-8") as fh:
            json.dump(
                {
                    "measured": True,
                    "rootfs_path": rootfs_path,
                    "rootfs_ok": rootfs_ok,
                    "host_mode_ok": host_mode_ok,
                    "status_json_runs_ms": [round(x, 2) for x in status_latencies_ms],
                    "status_json_median_ms": round(status_median, 2),
                    "gui_activate_ms": round(gui_ready_ms, 2) if gui_ready_ms is not None else None,
                    "session_launch": session_timing,
                },
                fh,
                indent=2,
            )
finally:
    shutil.rmtree(td, ignore_errors=True)
PY
