#!/usr/bin/env bash
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"

OUT_DIR="/tmp/safebox-bench-$(date +%Y%m%d-%H%M%S)"
ROOTFS_PATH="/var/lib/safebox/rootfs"
SIMULATE_NOBLE=0
SIM_CACHE_DIR=""
CPU_DURATION=6

usage() {
    cat << 'EOF'
Usage: run_all.sh [OPTIONS]
  --out-dir <DIR>       Output directory for JSON and log summaries
  --rootfs <PATH>       RootFS path (default: /var/lib/safebox/rootfs)
  --simulate-noble      Include Ubuntu 24.04 (noble) apt dependency simulation
  --cache-dir <PATH>    Isolated apt cache directory for --simulate-noble
  --duration <SECS>     CPU sampling duration in seconds (default: 6)
  -h, --help            Show this help message
EOF
}

while [ "$#" -gt 0 ]; do
    case "$1" in
        --out-dir)
            OUT_DIR="${2:?--out-dir requires a directory}"
            shift 2
            ;;
        --rootfs)
            ROOTFS_PATH="${2:?--rootfs requires a path}"
            shift 2
            ;;
        --simulate-noble)
            SIMULATE_NOBLE=1
            shift
            ;;
        --cache-dir)
            SIM_CACHE_DIR="${2:?--cache-dir requires a directory}"
            shift 2
            ;;
        --duration)
            CPU_DURATION="${2:?--duration requires seconds}"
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

mkdir -p "$OUT_DIR"

printf 'SafeBox Benchmark Suite -> Output directory: %s\n\n' "$OUT_DIR"

if [ -d "$ROOTFS_PATH" ]; then
    "${SCRIPT_DIR}/bench_disk.sh" --rootfs "$ROOTFS_PATH" --json "${OUT_DIR}/disk_live.json"
    printf '\n'
elif [ "$SIMULATE_NOBLE" -eq 0 ]; then
    "${SCRIPT_DIR}/bench_disk.sh" --rootfs "$ROOTFS_PATH" --json "${OUT_DIR}/disk_live.json"
    printf '\n'
fi

if [ "$SIMULATE_NOBLE" -eq 1 ]; then
    if [ -n "$SIM_CACHE_DIR" ]; then
        "${SCRIPT_DIR}/bench_disk.sh" --simulate-noble --cache-dir "$SIM_CACHE_DIR" --json "${OUT_DIR}/disk_noble_sim.json"
    else
        "${SCRIPT_DIR}/bench_disk.sh" --simulate-noble --json "${OUT_DIR}/disk_noble_sim.json"
    fi
    printf '\n'
fi

"${SCRIPT_DIR}/bench_ram.sh" --gui-idle --json "${OUT_DIR}/ram_gui_idle.json"
printf '\n'

"${SCRIPT_DIR}/bench_cpu.sh" --gui-idle --duration "$CPU_DURATION" --json "${OUT_DIR}/cpu_gui_idle.json"
printf '\n'

"${SCRIPT_DIR}/bench_startup.sh" --rootfs "$ROOTFS_PATH" --json "${OUT_DIR}/startup.json"
printf '\n'

"${SCRIPT_DIR}/bench_ram.sh" --live-session --scenario idle --json "${OUT_DIR}/ram_live_session.json"
printf '\n'

"${SCRIPT_DIR}/bench_cpu.sh" --live-session --duration "$CPU_DURATION" --scenario idle --json "${OUT_DIR}/cpu_live_session.json"
printf '\n'

printf 'Benchmark JSON artifacts saved under: %s\n' "$OUT_DIR"
