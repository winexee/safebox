#!/usr/bin/env bash
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
REPO_ROOT="$(cd "${SCRIPT_DIR}/../.." && pwd)"

MODE=""
DURATION=10
SCENARIO="idle"
JSON_OUT=""
CORE_BIN_OVERRIDE=""
GUI_SCRIPT_OVERRIDE=""
SHARE_DIR_OVERRIDE=""

usage() {
    cat << 'EOF'
Usage: bench_cpu.sh [OPTIONS]
  --gui-idle              Launch isolated SafeBox GUI under Xvfb and measure idle CPU%
  --live-session          Sample active SafeBox session CPU% (core, Xephyr, cgroup)
  --duration <SECS>       Sampling duration in seconds (default: 10)
  --scenario <NAME>       Scenario label (idle|app-launch|browser)
  --core-bin <PATH>       Override safebox-core executable path
  --gui-script <PATH>     Override safebox_gui.py path
  --share-dir <PATH>      Override share directory path
  --json <FILE>           Write JSON results to FILE
  -h, --help              Show this help message
EOF
}

while [ "$#" -gt 0 ]; do
    case "$1" in
        --gui-idle)
            MODE="gui_idle"
            shift
            ;;
        --live-session)
            MODE="live_session"
            shift
            ;;
        --duration)
            DURATION="${2:?--duration requires seconds}"
            shift 2
            ;;
        --scenario)
            SCENARIO="${2:?--scenario requires a name}"
            shift 2
            ;;
        --core-bin)
            CORE_BIN_OVERRIDE="${2:?--core-bin requires a path}"
            shift 2
            ;;
        --gui-script)
            GUI_SCRIPT_OVERRIDE="${2:?--gui-script requires a path}"
            shift 2
            ;;
        --share-dir)
            SHARE_DIR_OVERRIDE="${2:?--share-dir requires a path}"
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

if [ -z "$MODE" ]; then
    MODE="gui_idle"
fi

resolve_core_bin() {
    if [ -n "$CORE_BIN_OVERRIDE" ] && [ -x "$CORE_BIN_OVERRIDE" ]; then
        printf '%s\n' "$CORE_BIN_OVERRIDE"
    elif [ -x "${REPO_ROOT}/target/release/safebox-core" ]; then
        printf '%s\n' "${REPO_ROOT}/target/release/safebox-core"
    elif command -v safebox-core >/dev/null 2>&1; then
        command -v safebox-core
    else
        printf '[ERROR] safebox-core binary not found.\n' >&2
        exit 1
    fi
}

if [ "$MODE" = "gui_idle" ]; then
    python3 - "$REPO_ROOT" "$DURATION" "$JSON_OUT" "$GUI_SCRIPT_OVERRIDE" "$SHARE_DIR_OVERRIDE" "$CORE_BIN_OVERRIDE" << 'PY'
import glob
import json
import os
import shutil
import signal
import subprocess
import sys
import tempfile
import time

repo_root, duration, json_out, gui_override, share_override, core_override = (
    sys.argv[1],
    float(sys.argv[2]),
    sys.argv[3],
    sys.argv[4],
    sys.argv[5],
    sys.argv[6],
)
sys.path.insert(0, os.path.join(repo_root, "scripts/benchmark"))
from bench_common import read_cpu_ticks, sanitize_json
hz = os.sysconf("SC_CLK_TCK")

td = tempfile.mkdtemp(prefix="sb_bench_cpu_")
proc = None
try:
    env = os.environ.copy()
    env.pop("WAYLAND_DISPLAY", None)
    env["NO_AT_BRIDGE"] = "1"
    env["GSK_RENDERER"] = "cairo"
    env["GDK_BACKEND"] = "x11"
    env["GTK_USE_PORTAL"] = "0"
    env["HOME"] = td
    env["XDG_CONFIG_HOME"] = os.path.join(td, "config")
    env["XDG_RUNTIME_DIR"] = os.path.join(td, "run")
    os.makedirs(env["XDG_RUNTIME_DIR"], mode=0o700, exist_ok=True)
    if core_override and os.path.isfile(core_override):
        env["SAFEBOX_BIN_DIR"] = os.path.dirname(core_override)
    elif os.path.isdir(os.path.join(repo_root, "target/release")):
        env["SAFEBOX_BIN_DIR"] = os.path.join(repo_root, "target/release")
    share_dir = share_override or os.path.join(repo_root, "usr/share/safebox")
    env["SAFEBOX_SHARE_DIR"] = share_dir

    gui_script = gui_override or os.path.join(share_dir, "safebox_gui.py")
    proc = subprocess.Popen(
        ["xvfb-run", "-a", "-s", "-screen 0 1280x800x24", "python3", gui_script],
        env=env,
        stdout=subprocess.DEVNULL,
        stderr=subprocess.DEVNULL,
        start_new_session=True,
    )

    gui_pid = None
    for _ in range(100):
        time.sleep(0.05)
        for pdir in glob.glob("/proc/[0-9]*"):
            try:
                comm = open(f"{pdir}/comm", encoding="utf-8").read().strip()
                cmd = open(f"{pdir}/cmdline", "rb").read().decode("utf-8", "ignore")
                environ_raw = open(f"{pdir}/environ", "rb").read()
                if comm.startswith("python") and "safebox_gui.py" in cmd and td.encode() in environ_raw:
                    gui_pid = int(os.path.basename(pdir))
                    break
            except OSError:
                continue
        if gui_pid:
            break

    if not gui_pid:
        raise RuntimeError("Could not locate isolated safebox_gui.py process under Xvfb")

    time.sleep(2.5)
    c0 = read_cpu_ticks(gui_pid)
    t0 = time.monotonic()
    time.sleep(duration)
    c1 = read_cpu_ticks(gui_pid)
    dt = time.monotonic() - t0
    cpu_pct = ((c1 - c0) / hz) / dt * 100.0

    print(f"=== SafeBox GUI Idle CPU Benchmark ({dt:.2f}s) ===")
    print(f"PID   : {gui_pid}")
    print(f"CPU%  : {cpu_pct:.3f}%")

    if json_out:
        with open(json_out, "w", encoding="utf-8") as fh:
            json.dump(
                sanitize_json(
                    {
                        "mode": "gui_idle",
                        "measured": cpu_pct is not None,
                        "pid": gui_pid,
                        "duration_s": round(dt, 3),
                        "cpu_percent": round(cpu_pct, 4) if cpu_pct is not None else None,
                    },
                    repo_root=repo_root,
                    tmp_root=td,
                ),
                fh,
                indent=2,
            )
finally:
    if proc is not None:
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
    shutil.rmtree(td, ignore_errors=True)
PY
else
    CORE_BIN="$(resolve_core_bin)"
    python3 - "$REPO_ROOT" "$CORE_BIN" "$DURATION" "$SCENARIO" "$JSON_OUT" << 'PY'
import json
import os
import subprocess
import sys
import time

repo_root, core_bin, duration, scenario, json_out = sys.argv[1], sys.argv[2], float(sys.argv[3]), sys.argv[4], sys.argv[5]
sys.path.insert(0, os.path.join(repo_root, "scripts/benchmark"))
from bench_common import read_cpu_ticks, sanitize_json
hz = os.sysconf("SC_CLK_TCK")

def query_status():
    res = subprocess.run([core_bin, "status", "--json"], capture_output=True, text=True, check=True)
    return json.loads(res.stdout)

j1 = query_status()
if not j1.get("running"):
    print(f"[INFO] No active SafeBox session running (scenario={scenario}); live session CPU not measured.")
    if json_out:
        with open(json_out, "w", encoding="utf-8") as fh:
            json.dump(
                {"mode": "live_session", "scenario": scenario, "measured": False, "reason": "No active SafeBox session"},
                fh,
                indent=2,
            )
    raise SystemExit(0)

core_pid = j1.get("core_pid")
xephyr_pid = j1.get("xephyr_pid")
c0 = read_cpu_ticks(core_pid) if core_pid else None
x0 = read_cpu_ticks(xephyr_pid) if xephyr_pid else None
cg0 = j1.get("cpu_usage_usec")
t0 = time.monotonic()

time.sleep(duration)

j2 = query_status()
dt = time.monotonic() - t0
c1 = read_cpu_ticks(core_pid) if core_pid else None
x1 = read_cpu_ticks(xephyr_pid) if xephyr_pid else None
cg1 = j2.get("cpu_usage_usec")

core_pct = ((c1 - c0) / hz) / dt * 100.0 if (c0 is not None and c1 is not None) else None
xep_pct = ((x1 - x0) / hz) / dt * 100.0 if (x0 is not None and x1 is not None) else None
cg_pct = ((cg1 - cg0) / 1e6) / dt * 100.0 if (cg0 is not None and cg1 is not None) else None

print(f"=== SafeBox Live Session CPU Benchmark (scenario={scenario}, {dt:.2f}s) ===")
print(f"Desktop / Mode     : {j2.get('desktop')} ({j2.get('mode')})")
print(f"safebox-core CPU%  : {core_pct:.3f}%" if core_pct is not None else "safebox-core CPU%  : N/A")
print(f"Xephyr CPU%        : {xep_pct:.3f}%" if xep_pct is not None else "Xephyr CPU%        : N/A")
print(f"Sandbox cgroup CPU%: {cg_pct:.3f}%" if cg_pct is not None else "Sandbox cgroup CPU%: N/A")

if json_out:
    with open(json_out, "w", encoding="utf-8") as fh:
        json.dump(
            sanitize_json(
                {
                    "mode": "live_session",
                    "scenario": scenario,
                    "measured": True,
                    "duration_s": round(dt, 3),
                    "core_cpu_percent": round(core_pct, 4) if core_pct is not None else None,
                    "xephyr_cpu_percent": round(xep_pct, 4) if xep_pct is not None else None,
                    "sandbox_cgroup_cpu_percent": round(cg_pct, 4) if cg_pct is not None else None,
                },
                repo_root=repo_root,
            ),
            fh,
            indent=2,
        )
PY
fi
