#!/usr/bin/env bash
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
REPO_ROOT="$(cd "${SCRIPT_DIR}/../.." && pwd)"

OUT_DIR="/tmp/safebox-bench-$(date +%Y%m%d-%H%M%S)"
ROOTFS_PATH="/var/lib/safebox/rootfs"
SESSION_MODE="rootfs"
DESKTOP="cinnamon"
RESOLUTION="1280x800"
CPU_DURATION=30
REPEATS=5
SETTLE_SECS=5
NET_MODE=0
SIMULATE_NOBLE=0
SIMULATE_JAMMY=0
SIM_CACHE_DIR=""
CORE_BIN_OVERRIDE=""
GUI_SCRIPT_OVERRIDE=""
SHARE_DIR_OVERRIDE=""
LABEL=""
COMPARE_OLD_DIR=""
COMPARE_OLD_REF=""
OLD_ROOTFS=""

usage() {
    cat << 'EOF'
Usage: run_all.sh [OPTIONS]
  --out-dir <DIR>             Output directory for JSON/Markdown artifacts
  --rootfs <PATH>             RootFS path (default: /var/lib/safebox/rootfs)
  --mode <rootfs|host>        Sandbox session mode (default: rootfs)
  --desktop <cinnamon|auto|openbox>  Desktop environment (default: cinnamon)
  --resolution <WxH>          Virtual display resolution (default: 1280x800)
  --duration <SECS>           Sampling duration per scenario in seconds (default: 30)
  --repeats <N>               Number of repeated runs per scenario (default: 5)
  --settle <SECS>             Settle time after Cinnamon boot before idle sampling (default: 5)
  --net <0|1>                 Guest network mode for benchmark (default: 0)
  --simulate-noble            Include Ubuntu 24.04 (noble) apt metadata simulation
  --simulate-jammy            Include Ubuntu 22.04 (jammy) apt metadata simulation
  --cache-dir <PATH>          Isolated apt cache directory for simulation
  --core-bin <PATH>           Override safebox-core executable path
  --gui-script <PATH>         Override safebox_gui.py path
  --share-dir <PATH>          Override share directory path
  --label <TEXT>              Optional label for this benchmark run
  --compare-old-dir <DIR>     Compare results against an existing baseline output dir
  --compare-old-ref <REF>     Build and compare against a git ref via compare_versions.py
  --old-rootfs <PATH>         RootFS path to use when --compare-old-ref runs
  -h, --help                  Show this help message
EOF
}

while [ "$#" -gt 0 ]; do
    case "$1" in
        --out-dir) OUT_DIR="${2:?--out-dir requires a directory}"; shift 2 ;;
        --rootfs) ROOTFS_PATH="${2:?--rootfs requires a path}"; shift 2 ;;
        --mode) SESSION_MODE="${2:?--mode requires rootfs|host}"; shift 2 ;;
        --desktop) DESKTOP="${2:?--desktop requires a desktop}"; shift 2 ;;
        --resolution) RESOLUTION="${2:?--resolution requires WxH}"; shift 2 ;;
        --duration) CPU_DURATION="${2:?--duration requires seconds}"; shift 2 ;;
        --repeats) REPEATS="${2:?--repeats requires a count}"; shift 2 ;;
        --settle) SETTLE_SECS="${2:?--settle requires seconds}"; shift 2 ;;
        --net) NET_MODE="${2:?--net requires 0 or 1}"; shift 2 ;;
        --simulate-noble) SIMULATE_NOBLE=1; shift ;;
        --simulate-jammy) SIMULATE_JAMMY=1; shift ;;
        --cache-dir) SIM_CACHE_DIR="${2:?--cache-dir requires a directory}"; shift 2 ;;
        --core-bin) CORE_BIN_OVERRIDE="${2:?--core-bin requires a path}"; shift 2 ;;
        --gui-script) GUI_SCRIPT_OVERRIDE="${2:?--gui-script requires a path}"; shift 2 ;;
        --share-dir) SHARE_DIR_OVERRIDE="${2:?--share-dir requires a path}"; shift 2 ;;
        --label) LABEL="${2:?--label requires text}"; shift 2 ;;
        --compare-old-dir) COMPARE_OLD_DIR="${2:?--compare-old-dir requires a dir}"; shift 2 ;;
        --compare-old-ref) COMPARE_OLD_REF="${2:?--compare-old-ref requires a git ref}"; shift 2 ;;
        --old-rootfs) OLD_ROOTFS="${2:?--old-rootfs requires a path}"; shift 2 ;;
        -h|--help) usage; exit 0 ;;
        *) printf 'Unknown option: %s\n' "$1" >&2; usage >&2; exit 2 ;;
    esac
done

mkdir -p "$OUT_DIR"
printf 'SafeBox Benchmark Suite -> Output directory: %s\n\n' "$OUT_DIR"

# 1. Live RootFS disk benchmark (use passwordless sudo if non-root so 0700 dirs are measured accurately)
if [ -d "$ROOTFS_PATH" ] && [ "$(id -u)" -ne 0 ] && command -v sudo >/dev/null 2>&1 && sudo -n true 2>/dev/null; then
    sudo -n "${SCRIPT_DIR}/bench_disk.sh" --rootfs "$ROOTFS_PATH" --json "${OUT_DIR}/disk_live.json"
    sudo -n chown "$(id -u):$(id -g)" "${OUT_DIR}/disk_live.json" 2>/dev/null || true
else
    "${SCRIPT_DIR}/bench_disk.sh" --rootfs "$ROOTFS_PATH" --json "${OUT_DIR}/disk_live.json"
fi
printf '\n'

# Optional APT metadata simulations (strictly separate from live disk)
if [ "$SIMULATE_NOBLE" -eq 1 ]; then
    if [ -n "$SIM_CACHE_DIR" ]; then
        "${SCRIPT_DIR}/bench_disk.sh" --simulate-noble --cache-dir "$SIM_CACHE_DIR" --json "${OUT_DIR}/disk_noble_sim.json"
    else
        "${SCRIPT_DIR}/bench_disk.sh" --simulate-noble --json "${OUT_DIR}/disk_noble_sim.json"
    fi
    printf '\n'
fi
if [ "$SIMULATE_JAMMY" -eq 1 ]; then
    if [ -n "$SIM_CACHE_DIR" ]; then
        "${SCRIPT_DIR}/bench_disk.sh" --simulate-jammy --cache-dir "$SIM_CACHE_DIR" --json "${OUT_DIR}/disk_jammy_sim.json"
    else
        "${SCRIPT_DIR}/bench_disk.sh" --simulate-jammy --json "${OUT_DIR}/disk_jammy_sim.json"
    fi
    printf '\n'
fi

# 2. Startup latency (status --json median + GUI launch-to-activate)
startup_args=(--rootfs "$ROOTFS_PATH" --resolution "$RESOLUTION" --json "${OUT_DIR}/startup.json")
[ -n "$CORE_BIN_OVERRIDE" ] && startup_args+=(--core-bin "$CORE_BIN_OVERRIDE")
[ -n "$GUI_SCRIPT_OVERRIDE" ] && startup_args+=(--gui-script "$GUI_SCRIPT_OVERRIDE")
[ -n "$SHARE_DIR_OVERRIDE" ] && startup_args+=(--share-dir "$SHARE_DIR_OVERRIDE")
"${SCRIPT_DIR}/bench_startup.sh" "${startup_args[@]}"
printf '\n'

# 3. Isolated 8-scenario live benchmark (GUI idle -> Cinnamon boot/idle -> Nemo -> Epiphany -> Terminal -> Multi-app -> Shutdown)
session_args=(
    --rootfs "$ROOTFS_PATH"
    --mode "$SESSION_MODE"
    --desktop "$DESKTOP"
    --resolution "$RESOLUTION"
    --duration "$CPU_DURATION"
    --repeats "$REPEATS"
    --settle "$SETTLE_SECS"
    --net "$NET_MODE"
    --json-out "${OUT_DIR}/sessions.json"
)
[ -n "$CORE_BIN_OVERRIDE" ] && session_args+=(--core-bin "$CORE_BIN_OVERRIDE")
[ -n "$GUI_SCRIPT_OVERRIDE" ] && session_args+=(--gui-script "$GUI_SCRIPT_OVERRIDE")
[ -n "$SHARE_DIR_OVERRIDE" ] && session_args+=(--share-dir "$SHARE_DIR_OVERRIDE")
[ -n "$LABEL" ] && session_args+=(--label "$LABEL")
python3 "${SCRIPT_DIR}/bench_session.py" "${session_args[@]}"
printf '\n'

# 4. Aggregate sanitized summary.json
python3 - "$REPO_ROOT" "$OUT_DIR" << 'PY'
import json, os, sys
repo_root, out_dir = sys.argv[1], sys.argv[2]
sys.path.insert(0, os.path.join(repo_root, "scripts/benchmark"))
from bench_common import sanitize_json

def load_opt(name):
    p = os.path.join(out_dir, name)
    if os.path.isfile(p):
        with open(p, encoding="utf-8") as fh:
            return json.load(fh)
    return None

sessions = load_opt("sessions.json") or {}
summary = {
    "schema_version": 2,
    "metadata": sessions.get("metadata", {}),
    "disk_live": load_opt("disk_live.json"),
    "disk_noble_sim": load_opt("disk_noble_sim.json"),
    "disk_jammy_sim": load_opt("disk_jammy_sim.json"),
    "startup": load_opt("startup.json"),
    "heartbeat_check": sessions.get("heartbeat_check", {"checked": False}),
    "scenarios": sessions.get("scenarios", {}),
}
with open(os.path.join(out_dir, "summary.json"), "w", encoding="utf-8") as fh:
    json.dump(sanitize_json(summary, repo_root=repo_root), fh, indent=2)
PY

printf 'Benchmark JSON artifacts saved under: %s\n' "$OUT_DIR"

# 5. Optional automatic version comparison (AŞAMA 5)
if [ -n "$COMPARE_OLD_DIR" ] || [ -n "$COMPARE_OLD_REF" ]; then
    cmp_args=(--new-dir "$OUT_DIR" --json-out "${OUT_DIR}/comparison.json" --md-out "${OUT_DIR}/comparison.md")
    [ -n "$COMPARE_OLD_DIR" ] && cmp_args+=(--old-dir "$COMPARE_OLD_DIR")
    [ -n "$COMPARE_OLD_REF" ] && cmp_args+=(--old-ref "$COMPARE_OLD_REF")
    [ -n "$OLD_ROOTFS" ] && cmp_args+=(--old-rootfs "$OLD_ROOTFS")
    [ -n "$LABEL" ] && cmp_args+=(--new-label "$LABEL")
    python3 "${SCRIPT_DIR}/compare_versions.py" "${cmp_args[@]}"
fi
