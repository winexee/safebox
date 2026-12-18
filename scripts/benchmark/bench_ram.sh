#!/usr/bin/env bash
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
REPO_ROOT="$(cd "${SCRIPT_DIR}/../.." && pwd)"

MODE=""
SCENARIO="idle"
JSON_OUT=""

usage() {
    cat << 'EOF'
Usage: bench_ram.sh [OPTIONS]
  --gui-idle              Launch isolated SafeBox GUI under Xvfb and measure idle RSS/PSS
  --live-session          Measure currently active SafeBox session RSS/PSS & cgroup memory
  --scenario <NAME>       Label for live-session report (idle|cinnamon-boot|cinnamon-idle|nemo|epiphany|full)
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
        --scenario)
            SCENARIO="${2:?--scenario requires a name}"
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
    if [ -x "${REPO_ROOT}/target/release/safebox-core" ]; then
        printf '%s\n' "${REPO_ROOT}/target/release/safebox-core"
    elif command -v safebox-core >/dev/null 2>&1; then
        command -v safebox-core
    else
        printf '[ERROR] safebox-core binary not found.\n' >&2
        exit 1
    fi
}

if [ "$MODE" = "gui_idle" ]; then
    python3 - "$REPO_ROOT" "$JSON_OUT" << 'PY'
import glob
import json
import os
import shutil
import signal
import subprocess
import sys
import tempfile
import time

repo_root, json_out = sys.argv[1], sys.argv[2]

def read_mem_kib(pid):
    rss_kib = pss_kib = None
    try:
        with open(f"/proc/{pid}/smaps_rollup", encoding="utf-8") as fh:
            for line in fh:
                if line.startswith("Rss:"):
                    rss_kib = int(line.split()[1])
                elif line.startswith("Pss:"):
                    pss_kib = int(line.split()[1])
    except OSError:
        pass
    if rss_kib is None:
        try:
            with open(f"/proc/{pid}/status", encoding="utf-8") as fh:
                for line in fh:
                    if line.startswith("VmRSS:"):
                        rss_kib = int(line.split()[1])
        except OSError:
            pass
    return rss_kib, pss_kib

td = tempfile.mkdtemp(prefix="sb_bench_ram_")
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
    if os.path.isdir(os.path.join(repo_root, "target/release")):
        env["SAFEBOX_BIN_DIR"] = os.path.join(repo_root, "target/release")
    env["SAFEBOX_SHARE_DIR"] = os.path.join(repo_root, "usr/share/safebox")

    gui_script = os.path.join(repo_root, "usr/share/safebox/safebox_gui.py")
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
    rss_kib, pss_kib = read_mem_kib(gui_pid)
    print("=== SafeBox GUI Idle RAM Benchmark ===")
    print(f"PID       : {gui_pid}")
    print(f"RSS       : {rss_kib / 1024:.2f} MiB ({rss_kib} KiB)" if rss_kib is not None else "RSS: N/A")
    print(f"PSS       : {pss_kib / 1024:.2f} MiB ({pss_kib} KiB)" if pss_kib is not None else "PSS: N/A")

    if json_out:
        with open(json_out, "w", encoding="utf-8") as fh:
            json.dump(
                {
                    "mode": "gui_idle",
                    "measured": True,
                    "pid": gui_pid,
                    "rss_kib": rss_kib,
                    "pss_kib": pss_kib,
                },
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
    python3 - "$CORE_BIN" "$SCENARIO" "$JSON_OUT" << 'PY'
import json
import os
import subprocess
import sys

core_bin, scenario, json_out = sys.argv[1], sys.argv[2], sys.argv[3]

def read_mem_kib(pid):
    rss_kib = pss_kib = None
    try:
        with open(f"/proc/{pid}/smaps_rollup", encoding="utf-8") as fh:
            for line in fh:
                if line.startswith("Rss:"):
                    rss_kib = int(line.split()[1])
                elif line.startswith("Pss:"):
                    pss_kib = int(line.split()[1])
    except OSError:
        pass
    if rss_kib is None:
        try:
            with open(f"/proc/{pid}/status", encoding="utf-8") as fh:
                for line in fh:
                    if line.startswith("VmRSS:"):
                        rss_kib = int(line.split()[1])
        except OSError:
            pass
    return rss_kib, pss_kib

status = subprocess.run([core_bin, "status", "--json"], capture_output=True, text=True, check=True)
data = json.loads(status.stdout)
if not data.get("running"):
    print(f"[INFO] No active SafeBox session running (scenario={scenario}); live session RAM not measured.")
    if json_out:
        with open(json_out, "w", encoding="utf-8") as fh:
            json.dump(
                {"mode": "live_session", "scenario": scenario, "measured": False, "reason": "No active SafeBox session"},
                fh,
                indent=2,
            )
    raise SystemExit(0)

core_pid = data.get("core_pid")
xephyr_pid = data.get("xephyr_pid")
child_pid = data.get("child_pid")

core_rss, core_pss = read_mem_kib(core_pid) if core_pid else (None, None)
xep_rss, xep_pss = read_mem_kib(xephyr_pid) if xephyr_pid else (None, None)
cg_cur = data.get("memory_usage_bytes")
cg_peak = None
scope_procs = []

if child_pid:
    try:
        cg_raw = open(f"/proc/{child_pid}/cgroup", encoding="utf-8").read()
        for line in cg_raw.splitlines():
            if line.startswith("0::"):
                rel = line[3:].lstrip("/")
                cg_dir = os.path.join("/sys/fs/cgroup", rel)
                peak_path = os.path.join(cg_dir, "memory.peak")
                if os.path.exists(peak_path):
                    cg_peak = int(open(peak_path, encoding="utf-8").read().strip())
                procs_path = os.path.join(cg_dir, "cgroup.procs")
                if os.path.exists(procs_path):
                    for raw_pid in open(procs_path, encoding="utf-8").read().split():
                        p = int(raw_pid)
                        try:
                            comm = open(f"/proc/{p}/comm", encoding="utf-8").read().strip()
                        except OSError:
                            comm = "unknown"
                        r, s = read_mem_kib(p)
                        scope_procs.append({"pid": p, "comm": comm, "rss_kib": r, "pss_kib": s})
    except OSError:
        pass

print(f"=== SafeBox Live Session RAM Benchmark (scenario={scenario}) ===")
print(f"Desktop / Mode     : {data.get('desktop')} ({data.get('mode')})")
print(f"safebox-core PID {core_pid}: RSS={core_rss/1024:.2f} MiB, PSS={core_pss/1024 if core_pss else 0:.2f} MiB" if core_rss else "safebox-core: N/A")
print(f"Xephyr PID {xephyr_pid}: RSS={xep_rss/1024:.2f} MiB, PSS={xep_pss/1024 if xep_pss else 0:.2f} MiB" if xep_rss else "Xephyr: N/A")
print(f"Cgroup mem.current : {cg_cur/1048576:.2f} MiB" if cg_cur is not None else "Cgroup mem.current : N/A")
print(f"Cgroup mem.peak    : {cg_peak/1048576:.2f} MiB" if cg_peak is not None else "Cgroup mem.peak    : N/A")
if scope_procs:
    print("\nProcesses inside safebox-app.scope:")
    for item in sorted(scope_procs, key=lambda x: x["rss_kib"] or 0, reverse=True):
        r_mib = f"{item['rss_kib']/1024:.2f}" if item["rss_kib"] is not None else "N/A"
        p_mib = f"{item['pss_kib']/1024:.2f}" if item["pss_kib"] is not None else "N/A"
        print(f"  pid={item['pid']:<7} comm={item['comm']:<22} RSS={r_mib:>7} MiB  PSS={p_mib:>7} MiB")

if json_out:
    with open(json_out, "w", encoding="utf-8") as fh:
        json.dump(
            {
                "mode": "live_session",
                "scenario": scenario,
                "measured": True,
                "desktop": data.get("desktop"),
                "sandbox_mode": data.get("mode"),
                "core": {"pid": core_pid, "rss_kib": core_rss, "pss_kib": core_pss},
                "xephyr": {"pid": xephyr_pid, "rss_kib": xep_rss, "pss_kib": xep_pss},
                "cgroup_memory_current_bytes": cg_cur,
                "cgroup_memory_peak_bytes": cg_peak,
                "scope_processes": scope_procs,
            },
            fh,
            indent=2,
        )
PY
fi
