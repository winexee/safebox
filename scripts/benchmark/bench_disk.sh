#!/usr/bin/env bash
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
REPO_ROOT="$(cd "${SCRIPT_DIR}/../.." && pwd)"

ROOTFS_PATH="/var/lib/safebox/rootfs"
SIMULATE_NOBLE=0
CACHE_DIR=""
JSON_OUT=""

usage() {
    cat << 'EOF'
Usage: bench_disk.sh [OPTIONS]
  --rootfs <PATH>       RootFS directory to inspect (default: /var/lib/safebox/rootfs)
  --simulate-noble      Run unprivileged Ubuntu 24.04 (noble) apt dependency simulation
  --cache-dir <PATH>    Reuse or populate isolated apt cache directory for --simulate-noble
  --json <FILE>         Write JSON results to FILE
  -h, --help            Show this help message
EOF
}

while [ "$#" -gt 0 ]; do
    case "$1" in
        --rootfs)
            ROOTFS_PATH="${2:?--rootfs requires a path}"
            shift 2
            ;;
        --simulate-noble)
            SIMULATE_NOBLE=1
            shift
            ;;
        --cache-dir)
            CACHE_DIR="${2:?--cache-dir requires a path}"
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

run_live_rootfs_inspection() {
    if [ ! -d "$ROOTFS_PATH" ]; then
        printf '[INFO] Live RootFS not found at %s; cannot measure installed disk footprint.\n' "$ROOTFS_PATH"
        printf '[HINT] Run %s --simulate-noble to simulate Ubuntu 24.04 (noble) package footprint without root.\n' "$0"
        if [ -n "$JSON_OUT" ]; then
            python3 - "$ROOTFS_PATH" "$JSON_OUT" << 'PY'
import json, sys
with open(sys.argv[2], "w", encoding="utf-8") as fh:
    json.dump({"mode": "live", "rootfs_path": sys.argv[1], "measured": False, "reason": "RootFS directory not found"}, fh, indent=2)
PY
        fi
        return 0
    fi

    local total_bytes total_human admindir pkg_count pkg_installed_kb apt_cache_bytes apt_lists_bytes doc_bytes man_bytes locale_bytes
    total_bytes="$(du -sb "$ROOTFS_PATH" 2>/dev/null | cut -f1)"
    total_human="$(du -sh "$ROOTFS_PATH" 2>/dev/null | cut -f1)"
    admindir="${ROOTFS_PATH%/}/var/lib/dpkg"

    pkg_count=0
    pkg_installed_kb=0
    local top_pkgs_raw=""
    if [ -d "$admindir" ] && command -v dpkg-query >/dev/null 2>&1; then
        pkg_count="$(dpkg-query --admindir="$admindir" -W -f='${Package}\n' 2>/dev/null | wc -l || echo 0)"
        pkg_installed_kb="$(dpkg-query --admindir="$admindir" -W -f='${Installed-Size}\n' 2>/dev/null | awk '{s+=$1} END {print s+0}')"
        top_pkgs_raw="$(dpkg-query --admindir="$admindir" -W -f='${Installed-Size}\t${Package}\n' 2>/dev/null | sort -rn | head -n 25 || true)"
    fi

    local top_dirs_raw=""
    top_dirs_raw="$(du -x -B1 -d 2 "$ROOTFS_PATH" 2>/dev/null | sort -rn | head -n 16 || true)"

    dir_bytes() {
        local target="${ROOTFS_PATH%/}$1"
        if [ -e "$target" ]; then
            du -sb "$target" 2>/dev/null | cut -f1 || echo 0
        else
            echo 0
        fi
    }

    apt_cache_bytes="$(dir_bytes /var/cache/apt)"
    apt_lists_bytes="$(dir_bytes /var/lib/apt/lists)"
    doc_bytes="$(dir_bytes /usr/share/doc)"
    man_bytes="$(dir_bytes /usr/share/man)"
    locale_bytes="$(dir_bytes /usr/share/locale)"

    printf '=== SafeBox Live RootFS Disk Benchmark ===\n'
    printf 'RootFS Path       : %s\n' "$ROOTFS_PATH"
    printf 'Total Disk Size   : %s (%s bytes)\n' "$total_human" "$total_bytes"
    printf 'Installed Packages: %s\n' "$pkg_count"
    printf 'dpkg Installed-Sz : %.2f MiB (%s KiB)\n' "$(awk "BEGIN {printf \"%.2f\", $pkg_installed_kb / 1024}")" "$pkg_installed_kb"
    printf 'Remaining Caches/Docs:\n'
    printf '  /var/cache/apt  : %s bytes\n' "$apt_cache_bytes"
    printf '  /var/lib/apt/lists: %s bytes\n' "$apt_lists_bytes"
    printf '  /usr/share/doc  : %s bytes\n' "$doc_bytes"
    printf '  /usr/share/man  : %s bytes\n' "$man_bytes"
    printf '  /usr/share/locale: %s bytes\n' "$locale_bytes"

    if [ -n "$top_pkgs_raw" ]; then
        printf '\nTop 25 Largest Packages:\n'
        printf '%s\n' "$top_pkgs_raw" | awk '{printf "  %-36s %8.2f MiB\n", $2, $1/1024}'
    fi

    if [ -n "$top_dirs_raw" ]; then
        printf '\nLargest Directories (depth <= 2):\n'
        printf '%s\n' "$top_dirs_raw" | awk '{printf "  %-48s %8.2f MiB\n", $2, $1/1048576}'
    fi

    if [ -n "$JSON_OUT" ]; then
        python3 - "$ROOTFS_PATH" "$total_bytes" "$pkg_count" "$pkg_installed_kb" \
            "$apt_cache_bytes" "$apt_lists_bytes" "$doc_bytes" "$man_bytes" "$locale_bytes" \
            "$top_pkgs_raw" "$top_dirs_raw" "$JSON_OUT" << 'PY'
import json, sys

top_pkgs = []
for line in sys.argv[10].splitlines():
    parts = line.split(None, 1)
    if len(parts) == 2 and parts[0].isdigit():
        top_pkgs.append({"package": parts[1], "installed_kib": int(parts[0])})

top_dirs = []
for line in sys.argv[11].splitlines():
    parts = line.split(None, 1)
    if len(parts) == 2 and parts[0].isdigit():
        top_dirs.append({"path": parts[1], "bytes": int(parts[0])})

payload = {
    "mode": "live",
    "measured": True,
    "rootfs_path": sys.argv[1],
    "total_bytes": int(sys.argv[2]),
    "package_count": int(sys.argv[3]),
    "dpkg_installed_kib": int(sys.argv[4]),
    "remaining_bytes": {
        "var_cache_apt": int(sys.argv[5]),
        "var_lib_apt_lists": int(sys.argv[6]),
        "usr_share_doc": int(sys.argv[7]),
        "usr_share_man": int(sys.argv[8]),
        "usr_share_locale": int(sys.argv[9]),
    },
    "top_25_packages": top_pkgs,
    "largest_directories": top_dirs,
}
with open(sys.argv[12], "w", encoding="utf-8") as fh:
    json.dump(payload, fh, indent=2)
PY
    fi
}

_SIM_TEMP_DIR=""
cleanup_sim() {
    if [ -n "${_SIM_TEMP_DIR:-}" ] && [ -d "${_SIM_TEMP_DIR}" ]; then
        rm -rf "${_SIM_TEMP_DIR}"
    fi
}

run_simulate_noble() {
    local setup_rs="${REPO_ROOT}/crates/safebox-setup/src/main.rs"
    if [ ! -f "$setup_rs" ]; then
        printf '[ERROR] Cannot find %s\n' "$setup_rs" >&2
        exit 1
    fi

    local work_dir=""
    _SIM_TEMP_DIR=""
    trap cleanup_sim EXIT

    if [ -n "$CACHE_DIR" ]; then
        work_dir="$CACHE_DIR"
        mkdir -p "$work_dir"
    else
        _SIM_TEMP_DIR="$(mktemp -d -t safebox-noble-sim-XXXXXX)"
        work_dir="$_SIM_TEMP_DIR"
    fi

    python3 - "$setup_rs" "$work_dir" "$JSON_OUT" << 'PY'
import json
import os
import re
import subprocess
import sys

setup_rs, sim_dir, json_out = sys.argv[1], sys.argv[2], sys.argv[3]

with open(setup_rs, encoding="utf-8") as fh:
    src = fh.read()

m = re.search(r"const\s+ROOTFS_DESKTOP_PACKAGES:\s*&\[&str\]\s*=\s*&\[(.*?)\];", src, re.S)
if not m:
    raise RuntimeError("Could not parse ROOTFS_DESKTOP_PACKAGES from crates/safebox-setup/src/main.rs")
optimized_pkgs = re.findall(r'"([^"]+)"', m.group(1))

baseline_pkgs = [
    "cinnamon-core", "nemo", "gnome-terminal", "gnome-system-monitor", "gedit",
    "epiphany-browser", "adwaita-icon-theme", "dmz-cursor-theme", "gnome-themes-extra",
    "fonts-liberation", "dconf-cli", "dbus-x11", "locales", "fonts-noto",
    "yaru-theme-icon", "yaru-theme-gtk", "xdg-utils", "libgtk-3-0", "gvfs", "tumbler",
]

for sub in (
    "etc/apt",
    "var/lib/apt/lists/partial",
    "var/lib/dpkg",
    "var/cache/apt/archives/partial",
):
    os.makedirs(os.path.join(sim_dir, sub), exist_ok=True)

sources_path = os.path.join(sim_dir, "etc/apt/sources.list")
empty_status = os.path.join(sim_dir, "var/lib/dpkg/status")
if not os.path.exists(sources_path):
    with open(sources_path, "w", encoding="utf-8") as fh:
        fh.write(
            "deb [arch=amd64] http://archive.ubuntu.com/ubuntu noble main restricted universe multiverse\n"
            "deb [arch=amd64] http://archive.ubuntu.com/ubuntu noble-updates main restricted universe multiverse\n"
            "deb [arch=amd64] http://security.ubuntu.com/ubuntu noble-security main restricted universe multiverse\n"
        )
if not os.path.exists(empty_status):
    open(empty_status, "w", encoding="utf-8").close()

common_opts = [
    "-o", "APT::Architecture=amd64",
    "-o", f"Dir::State={sim_dir}/var/lib/apt",
    "-o", f"Dir::Cache={sim_dir}/var/cache/apt",
    "-o", f"Dir::Etc={sim_dir}/etc/apt",
    "-o", f"Dir::Etc::sourcelist={sources_path}",
    "-o", "Dir::Etc::sourceparts=-",
    "-o", "APT::Install-Recommends=0",
    "-o", "APT::Install-Suggests=0",
    "-o", "Acquire::Languages=none",
]

lists_dir = os.path.join(sim_dir, "var/lib/apt/lists")
has_noble_lists = any(
    name.endswith("_Packages") and "noble" in name
    for name in os.listdir(lists_dir)
)
if not has_noble_lists:
    upd = subprocess.run(
        ["apt-get", *common_opts, "-o", f"Dir::State::status={empty_status}", "update"],
        capture_output=True,
        text=True,
    )
    if upd.returncode != 0:
        raise RuntimeError(f"apt-get update failed in isolated sim dir: {upd.stderr.strip()}")

minbase_status = os.path.join(sim_dir, "var/lib/dpkg/status.minbase")
minbase_pkgs = set()
pkg_meta = {}
for fn in sorted(os.listdir(lists_dir)):
    if "_Packages" not in fn or "main_binary-amd64" not in fn:
        continue
    with open(os.path.join(lists_dir, fn), encoding="utf-8", errors="ignore") as fh:
        cur = {}
        for line in fh:
            line = line.rstrip("\n")
            if not line:
                pkg = cur.get("Package")
                if pkg:
                    if cur.get("Essential") == "yes" or cur.get("Priority") == "required" or pkg == "apt":
                        minbase_pkgs.add(pkg)
                    pkg_meta[pkg] = cur
                cur = {}
            elif ": " in line and not line.startswith(" "):
                k, v = line.split(": ", 1)
                cur[k] = v

r_min = subprocess.run(
    ["apt-get", *common_opts, "-o", f"Dir::State::status={empty_status}", "-s", "install", *sorted(minbase_pkgs)],
    capture_output=True,
    text=True,
    check=True,
)
minbase_closure = sorted({line.split()[1] for line in r_min.stdout.splitlines() if line.startswith("Inst ")})

with open(minbase_status, "w", encoding="utf-8") as fh:
    for p in minbase_closure:
        m_pkg = pkg_meta.get(p, {})
        fh.write(
            f"Package: {p}\n"
            f"Status: install ok installed\n"
            f"Priority: {m_pkg.get('Priority', 'optional')}\n"
            f"Section: {m_pkg.get('Section', 'misc')}\n"
            f"Installed-Size: {m_pkg.get('Installed-Size', '1')}\n"
            f"Architecture: {m_pkg.get('Architecture', 'amd64')}\n"
            f"Version: {m_pkg.get('Version', '1.0')}\n"
        )
        for hdr in ("Provides", "Pre-Depends", "Depends"):
            if hdr in m_pkg:
                fh.write(f"{hdr}: {m_pkg[hdr]}\n")
        fh.write("Description: minbase seed\n\n")

minbase_kib = sum(int(pkg_meta.get(p, {}).get("Installed-Size", 0)) for p in minbase_closure)

def simulate(pkgs):
    opts = [*common_opts, "-o", f"Dir::State::status={minbase_status}"]
    res = subprocess.run(["apt-get", *opts, "-s", "install", *pkgs], capture_output=True, text=True)
    if res.returncode != 0:
        raise RuntimeError(res.stderr.strip())
    inst = [line.split()[1] for line in res.stdout.splitlines() if line.startswith("Inst ")]
    sizes = {}
    dls = {}
    for i in range(0, len(inst), 100):
        chunk = inst[i : i + 100]
        show = subprocess.run(["apt-cache", *opts, "show", *chunk], capture_output=True, text=True, check=True)
        cur_pkg = None
        for line in show.stdout.splitlines():
            if line.startswith("Package: "):
                cur_pkg = line.split(": ", 1)[1].strip()
            elif cur_pkg and line.startswith("Installed-Size: ") and cur_pkg not in sizes:
                sizes[cur_pkg] = int(line.split(": ", 1)[1].strip())
            elif cur_pkg and line.startswith("Size: ") and cur_pkg not in dls:
                dls[cur_pkg] = int(line.split(": ", 1)[1].strip())
    return inst, sizes, dls

b_inst, b_sz, b_dl = simulate(baseline_pkgs)
o_inst, o_sz, o_dl = simulate(optimized_pkgs)

b_stage2_kib = sum(b_sz.values())
o_stage2_kib = sum(o_sz.values())
b_total_kib = minbase_kib + b_stage2_kib
o_total_kib = minbase_kib + o_stage2_kib
b_dl_bytes = sum(b_dl.values())
o_dl_bytes = sum(o_dl.values())

removed = sorted(set(b_inst) - set(o_inst), key=lambda p: b_sz.get(p, 0), reverse=True)
added = sorted(set(o_inst) - set(b_inst), key=lambda p: o_sz.get(p, 0), reverse=True)
top25_opt = sorted(o_inst, key=lambda p: o_sz.get(p, 0), reverse=True)[:25]

print("=== SafeBox Ubuntu 24.04 (noble) RootFS APT Simulation ===")
print(f"minbase seed          : {len(minbase_closure)} pkgs | {minbase_kib/1024:.2f} MiB Installed-Size")
print(
    f"Legacy Baseline       : +{len(b_inst)} stage2 ({len(minbase_closure)+len(b_inst)} total) pkgs | "
    f"Stage2={b_stage2_kib/1024:.2f} MiB | Total={b_total_kib/1024:.2f} MiB | Download={b_dl_bytes/1048576:.2f} MiB"
)
print(
    f"Current Optimized     : +{len(o_inst)} stage2 ({len(minbase_closure)+len(o_inst)} total) pkgs | "
    f"Stage2={o_stage2_kib/1024:.2f} MiB | Total={o_total_kib/1024:.2f} MiB | Download={o_dl_bytes/1048576:.2f} MiB"
)
print(
    f"Net Dependency Delta  : {len(o_inst)-len(b_inst)} pkgs | "
    f"Installed-Size={(o_total_kib-b_total_kib)/1024:.2f} MiB | Download={(o_dl_bytes-b_dl_bytes)/1048576:.2f} MiB"
)
print("\nTop 15 Removed Packages:")
for pkg in removed[:15]:
    print(f"  - {pkg:<32} {b_sz.get(pkg, 0)/1024:7.2f} MiB")
print("\nAdded Packages vs Baseline:")
for pkg in added:
    print(f"  + {pkg:<32} {o_sz.get(pkg, 0)/1024:7.2f} MiB")

if json_out:
    payload = {
        "mode": "simulate_noble",
        "measured": True,
        "minbase": {"packages": len(minbase_closure), "installed_kib": minbase_kib},
        "baseline": {
            "stage2_packages": len(b_inst),
            "total_packages": len(minbase_closure) + len(b_inst),
            "stage2_installed_kib": b_stage2_kib,
            "total_installed_kib": b_total_kib,
            "download_bytes": b_dl_bytes,
        },
        "optimized": {
            "stage2_packages": len(o_inst),
            "total_packages": len(minbase_closure) + len(o_inst),
            "stage2_installed_kib": o_stage2_kib,
            "total_installed_kib": o_total_kib,
            "download_bytes": o_dl_bytes,
            "top_25_stage2_packages": [
                {"package": p, "installed_kib": o_sz.get(p, 0)} for p in top25_opt
            ],
        },
        "delta": {
            "packages": len(o_inst) - len(b_inst),
            "installed_kib": o_total_kib - b_total_kib,
            "download_bytes": o_dl_bytes - b_dl_bytes,
        },
        "removed_packages": [{"package": p, "installed_kib": b_sz.get(p, 0)} for p in removed],
        "added_packages": [{"package": p, "installed_kib": o_sz.get(p, 0)} for p in added],
    }
    with open(json_out, "w", encoding="utf-8") as fh:
        json.dump(payload, fh, indent=2)
PY
}

if [ "$SIMULATE_NOBLE" -eq 1 ]; then
    run_simulate_noble
else
    run_live_rootfs_inspection
fi
