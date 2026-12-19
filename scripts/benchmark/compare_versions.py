#!/usr/bin/env python3
"""Compare old vs new SafeBox benchmark outputs and emit sanitized JSON + Markdown (AŞAMA 5)."""

from __future__ import annotations

import argparse
import json
import os
import shutil
import subprocess
import sys
import tempfile
from typing import Any

SCRIPT_DIR = os.path.dirname(os.path.abspath(__file__))
REPO_ROOT = os.path.abspath(os.path.join(SCRIPT_DIR, "..", ".."))
if SCRIPT_DIR not in sys.path:
    sys.path.insert(0, SCRIPT_DIR)

from bench_common import sanitize_json, sanitize_text  # noqa: E402

SCENARIO_ORDER = [
    ("gui_idle", "GUI boşta"),
    ("cinnamon_boot", "Cinnamon yeni açılmış"),
    ("cinnamon_idle", "Cinnamon boşta"),
    ("nemo_open", "Nemo açık"),
    ("epiphany_open", "Epiphany açık"),
    ("terminal_open", "GNOME Terminal açık"),
    ("multi_app", "Birden fazla uygulama açık"),
    ("shutdown", "SafeBox kapatılırken"),
]


def _load_summary(bench_dir: str | None) -> dict[str, Any] | None:
    if not bench_dir or not os.path.isdir(bench_dir):
        return None
    summary_path = os.path.join(bench_dir, "summary.json")
    if os.path.isfile(summary_path):
        with open(summary_path, encoding="utf-8") as fh:
            return json.load(fh)
    # Fallback: stitch legacy individual JSON files if summary.json is absent
    def _opt(name: str) -> dict[str, Any] | None:
        p = os.path.join(bench_dir, name)
        if os.path.isfile(p):
            with open(p, encoding="utf-8") as fh:
                return json.load(fh)
        return None

    sessions = _opt("sessions.json") or {}
    disk_live = _opt("disk_live.json")
    startup = _opt("startup.json")
    if not any((sessions, disk_live, startup)):
        return None
    return {
        "schema_version": 1,
        "metadata": sessions.get("metadata", {}),
        "disk_live": disk_live,
        "disk_noble_sim": _opt("disk_noble_sim.json"),
        "disk_jammy_sim": _opt("disk_jammy_sim.json"),
        "startup": startup,
        "heartbeat_check": sessions.get("heartbeat_check", {"checked": False}),
        "scenarios": sessions.get("scenarios", {}),
    }


def _build_and_run_old_ref(
    old_ref: str,
    new_meta: dict[str, Any],
    old_rootfs: str,
    out_dir: str,
) -> tuple[dict[str, Any] | None, str | None]:
    """Archive old_ref into an isolated temp dir, build offline, and run run_all.sh."""
    work = tempfile.mkdtemp(prefix="sb_cmp_oldref_")
    src_dir = os.path.join(work, "src")
    target_dir = os.path.join(work, "target")
    os.makedirs(src_dir, exist_ok=True)
    try:
        arch = subprocess.run(
            ["git", "-C", REPO_ROOT, "archive", old_ref],
            capture_output=True,
            check=False,
        )
        if arch.returncode != 0:
            return None, f"git archive {old_ref} failed: {arch.stderr.decode('utf-8', 'ignore').strip()}"
        extract = subprocess.run(["tar", "-x", "-C", src_dir], input=arch.stdout, capture_output=True)
        if extract.returncode != 0:
            return None, f"Failed to extract archive for {old_ref}"
        env = os.environ.copy()
        env["CARGO_TARGET_DIR"] = target_dir
        bld = subprocess.run(
            ["cargo", "build", "--release", "--offline", "--locked", "--workspace"],
            cwd=src_dir,
            env=env,
            capture_output=True,
            text=True,
        )
        if bld.returncode != 0:
            return None, f"Offline cargo build failed for {old_ref}: {bld.stderr.strip()[-300:]}"

        old_core = os.path.join(target_dir, "release/safebox-core")
        old_share = os.path.join(src_dir, "usr/share/safebox")
        old_gui = os.path.join(old_share, "safebox_gui.py")
        run_cmd = [
            os.path.join(SCRIPT_DIR, "run_all.sh"),
            "--out-dir",
            out_dir,
            "--rootfs",
            old_rootfs,
            "--mode",
            str(new_meta.get("mode") or "rootfs"),
            "--desktop",
            str(new_meta.get("desktop") or "cinnamon"),
            "--resolution",
            str(new_meta.get("resolution") or "1280x800"),
            "--duration",
            str(new_meta.get("duration_s") or 6),
            "--net",
            "1" if new_meta.get("net") else "0",
            "--core-bin",
            old_core,
            "--gui-script",
            old_gui,
            "--share-dir",
            old_share,
            "--label",
            f"Önceki sürüm ({old_ref})",
        ]
        res = subprocess.run(run_cmd, capture_output=True, text=True)
        if res.returncode != 0:
            return None, f"run_all.sh failed for {old_ref}: {res.stderr.strip()[-300:]}"
        return _load_summary(out_dir), None
    finally:
        shutil.rmtree(work, ignore_errors=True)


def _disk_mib(summary: dict[str, Any] | None) -> float | None:
    if not summary:
        return None
    d = summary.get("disk_live") or {}
    if not d.get("measured"):
        return None
    b = d.get("total_allocated_bytes")
    if b is None:
        b = d.get("total_bytes")
    return (float(b) / 1048576.0) if b is not None else None


def _pkg_count(summary: dict[str, Any] | None) -> int | None:
    if not summary:
        return None
    d = summary.get("disk_live") or {}
    if not d.get("measured"):
        return None
    val = d.get("package_count")
    return int(val) if val is not None else None


def _idle_ram_mib(summary: dict[str, Any] | None) -> float | None:
    if not summary:
        return None
    sc = (summary.get("scenarios") or {}).get("gui_idle") or {}
    if not sc.get("measured"):
        return None
    rss = sc.get("rss_kib")
    return (float(rss) / 1024.0) if rss is not None else None


def _cinnamon_ram_mib(summary: dict[str, Any] | None) -> float | None:
    if not summary:
        return None
    sc = (summary.get("scenarios") or {}).get("cinnamon_idle") or {}
    if not sc.get("measured"):
        return None
    cg = (sc.get("cgroup") or {}).get("memory_current_bytes")
    if cg is not None:
        return float(cg) / 1048576.0
    cin = (sc.get("cinnamon") or {}).get("rss_kib")
    if cin is not None:
        return float(cin) / 1024.0
    return None


def _idle_cpu_pct(summary: dict[str, Any] | None) -> float | None:
    if not summary:
        return None
    sc = (summary.get("scenarios") or {}).get("cinnamon_idle") or {}
    if sc.get("measured"):
        cg_cpu = (sc.get("cgroup") or {}).get("cpu_percent")
        if cg_cpu is not None:
            return float(cg_cpu)
    gui = (summary.get("scenarios") or {}).get("gui_idle") or {}
    if gui.get("measured") and gui.get("cpu_percent") is not None:
        return float(gui["cpu_percent"])
    return None


def _boot_ms(summary: dict[str, Any] | None) -> float | None:
    if not summary:
        return None
    sc = (summary.get("scenarios") or {}).get("cinnamon_boot") or {}
    if sc.get("measured") and sc.get("session_ready_ms") is not None:
        return float(sc["session_ready_ms"])
    return None


def _fmt_val(val: float | int | None, unit: str, reason: str = "Ölçülmedi") -> str:
    if val is None:
        return reason
    if isinstance(val, int) and unit == "":
        return f"{val}"
    if unit == "MiB":
        return f"{val:.2f} MiB"
    if unit == "%":
        return f"{val:.3f}%"
    if unit == "ms":
        return f"{val:.1f} ms"
    return f"{val} {unit}".strip()


def _fmt_delta(old_v: float | int | None, new_v: float | int | None, unit: str) -> str:
    if old_v is None or new_v is None:
        return "Ölçülmedi"
    diff = new_v - old_v
    if isinstance(old_v, int) and isinstance(new_v, int) and unit == "":
        return f"{diff:+d}"
    pct_s = ""
    if old_v != 0:
        pct_s = f" ({(diff / old_v) * 100.0:+.1f}%)"
    if unit == "MiB":
        return f"{diff:+.2f} MiB{pct_s}"
    if unit == "%":
        return f"{diff:+.3f} pp"
    if unit == "ms":
        return f"{diff:+.1f} ms{pct_s}"
    return f"{diff:+.2f} {unit}{pct_s}"


def _compare_conditions(old_meta: dict[str, Any], new_meta: dict[str, Any]) -> list[str]:
    warnings: list[str] = []
    if not old_meta:
        return warnings
    for key, label in [
        ("ubuntu_version", "Ubuntu sürümü"),
        ("resolution", "Ekran çözünürlüğü"),
        ("duration_s", "Örnekleme süresi"),
        ("desktop", "Masaüstü"),
        ("mode", "Çalışma modu"),
        ("net", "Ağ modu"),
    ]:
        ov = old_meta.get(key)
        nv = new_meta.get(key)
        if ov is not None and nv is not None and ov != nv:
            warnings.append(f"{label} farklı: önceki={ov}, yeni={nv}")
    return warnings


def build_comparison(
    old_summary: dict[str, Any] | None,
    new_summary: dict[str, Any],
    old_label: str,
    new_label: str,
    old_missing_reason: str | None = None,
) -> tuple[dict[str, Any], str]:
    old_meta = (old_summary or {}).get("metadata") or {}
    new_meta = new_summary.get("metadata") or {}
    warnings = _compare_conditions(old_meta, new_meta)

    idle_cpu_note = "Cinnamon boşta cgroup CPU%"
    if not ((new_summary.get("scenarios") or {}).get("cinnamon_idle") or {}).get("measured"):
        idle_cpu_note = "GUI boşta CPU%"

    row_specs = [
        ("RootFS boyutu", "rootfs_size_mib", _disk_mib(old_summary), _disk_mib(new_summary), "MiB"),
        ("Paket sayısı", "package_count", _pkg_count(old_summary), _pkg_count(new_summary), ""),
        ("Boşta RAM", "gui_idle_rss_mib", _idle_ram_mib(old_summary), _idle_ram_mib(new_summary), "MiB"),
        ("Cinnamon RAM", "cinnamon_idle_mem_mib", _cinnamon_ram_mib(old_summary), _cinnamon_ram_mib(new_summary), "MiB"),
        ("Boşta CPU", "idle_cpu_percent", _idle_cpu_pct(old_summary), _idle_cpu_pct(new_summary), "%"),
        ("Açılış süresi", "session_ready_ms", _boot_ms(old_summary), _boot_ms(new_summary), "ms"),
    ]

    old_reason_text = f"Ölçülmedi ({old_missing_reason})" if old_missing_reason else "Ölçülmedi"
    summary_rows: list[dict[str, Any]] = []
    for title, key, ov, nv, unit in row_specs:
        summary_rows.append(
            {
                "metric": title,
                "key": key,
                "unit": unit,
                "old": round(ov, 4) if isinstance(ov, float) else ov,
                "new": round(nv, 4) if isinstance(nv, float) else nv,
                "delta": round(nv - ov, 4) if (ov is not None and nv is not None and not isinstance(ov, int)) else ((nv - ov) if (ov is not None and nv is not None) else None),
            }
        )

    def _sc_mem_str(sc: dict[str, Any] | None) -> str:
        if not sc or not sc.get("measured"):
            return f"Ölçülmedi ({(sc or {}).get('reason', 'veri yok')})"
        if sc.get("scenario") == "gui_idle":
            rss = sc.get("rss_kib")
            pss = sc.get("pss_kib")
            parts = []
            if rss is not None:
                parts.append(f"RSS {rss / 1024:.2f} MiB")
            if pss is not None:
                parts.append(f"PSS {pss / 1024:.2f} MiB")
            return " / ".join(parts) or "Ölçülmedi"
        if sc.get("scenario") == "shutdown":
            pk = sc.get("pre_stop_cgroup_memory_peak_bytes")
            ms = sc.get("shutdown_ms")
            left = sc.get("leftover_processes")
            parts = []
            if ms is not None:
                parts.append(f"{ms:.1f} ms")
            if pk is not None:
                parts.append(f"peak {pk / 1048576:.2f} MiB")
            if left is not None:
                parts.append(f"artık={left}")
            return ", ".join(parts) or "Ölçülmedi"
        if sc.get("scenario") == "cinnamon_boot":
            parts = []
            if sc.get("session_ready_ms") is not None:
                parts.append(f"hazır {sc['session_ready_ms']:.1f} ms")
            if sc.get("xephyr_ready_ms") is not None:
                parts.append(f"Xephyr {sc['xephyr_ready_ms']:.1f} ms")
            cur = (sc.get("cgroup") or {}).get("memory_current_bytes")
            if cur is not None:
                parts.append(f"cg {cur / 1048576:.2f} MiB")
            pk = (sc.get("cgroup") or {}).get("memory_peak_bytes")
            if pk is not None:
                parts.append(f"peak {pk / 1048576:.2f} MiB")
            return ", ".join(parts) or "Ölçülmedi"
        cg = sc.get("cgroup") or {}
        cur = cg.get("memory_current_bytes")
        pk = cg.get("memory_peak_bytes")
        g_pss = (sc.get("guest_totals") or {}).get("pss_kib")
        parts = []
        if cur is not None:
            parts.append(f"cg {cur / 1048576:.2f} MiB")
        if pk is not None:
            parts.append(f"peak {pk / 1048576:.2f} MiB")
        if g_pss is not None:
            parts.append(f"PSS {g_pss / 1024:.2f} MiB")
        return ", ".join(parts) or "Ölçülmedi"

    def _sc_cpu_str(sc: dict[str, Any] | None) -> str:
        if not sc or not sc.get("measured"):
            return "Ölçülmedi"
        if sc.get("scenario") == "gui_idle":
            val = sc.get("cpu_percent")
            return f"{val:.3f}%" if val is not None else "Ölçülmedi"
        if sc.get("scenario") == "shutdown":
            return "—"
        cg_c = (sc.get("cgroup") or {}).get("cpu_percent")
        core_c = (sc.get("core") or {}).get("cpu_percent")
        xep_c = (sc.get("xephyr") or {}).get("cpu_percent")
        parts = []
        if cg_c is not None:
            parts.append(f"cg {cg_c:.2f}%")
        if core_c is not None:
            parts.append(f"core {core_c:.2f}%")
        if xep_c is not None:
            parts.append(f"Xephyr {xep_c:.2f}%")
        return ", ".join(parts) or "Ölçülmedi"

    scenario_rows = []
    old_scs = (old_summary or {}).get("scenarios") or {}
    new_scs = new_summary.get("scenarios") or {}
    for key, label in SCENARIO_ORDER:
        scenario_rows.append(
            {
                "key": key,
                "label": label,
                "old_memory": _sc_mem_str(old_scs.get(key)) if old_summary else old_reason_text,
                "old_cpu": _sc_cpu_str(old_scs.get(key)) if old_summary else "Ölçülmedi",
                "new_memory": _sc_mem_str(new_scs.get(key)),
                "new_cpu": _sc_cpu_str(new_scs.get(key)),
            }
        )

    old_dur_s = f"{old_meta['duration_s']} s" if old_meta.get("duration_s") is not None else "—"
    new_dur_s = f"{new_meta['duration_s']} s" if new_meta.get("duration_s") is not None else "—"
    md_lines = [
        "# SafeBox Sürüm Karşılaştırma Raporu",
        "",
        "## Test Koşulları",
        "",
        "| Parametre | Önceki sürüm | Yeni sürüm |",
        "|---|---|---|",
        f"| Etiket | {old_label} | {new_label} |",
        f"| Ubuntu sürümü | {old_meta.get('ubuntu_version', old_reason_text)} | {new_meta.get('ubuntu_version', 'bilinmiyor')} |",
        f"| Çözünürlük | {old_meta.get('resolution', '—')} | {new_meta.get('resolution', '—')} |",
        f"| Örnekleme süresi | {old_dur_s} | {new_dur_s} |",
        f"| Masaüstü / Mod / Ağ | {old_meta.get('desktop', '—')} / {old_meta.get('mode', '—')} / {old_meta.get('net', '—')} | {new_meta.get('desktop', '—')} / {new_meta.get('mode', '—')} / {new_meta.get('net', '—')} |",
        "",
    ]
    if warnings:
        md_lines.append("> **Uyarı:** Karşılaştırma koşullarında fark tespit edildi:")
        for w in warnings:
            md_lines.append(f"> - {w}")
        md_lines.append("")
    if old_summary is None:
        md_lines.append(f"> **Not:** {old_reason_text}. Tahmini veya uydurma veri yazılmamıştır.")
        md_lines.append("")

    md_lines.extend(
        [
            "## Özet Karşılaştırma",
            "",
            "| Metrik | Önceki sürüm | Yeni sürüm | Fark |",
            "|---|---|---|---|",
        ]
    )
    for title, _key, ov, nv, unit in row_specs:
        md_lines.append(
            f"| {title} | {_fmt_val(ov, unit, old_reason_text if old_summary is None else 'Ölçülmedi')} | {_fmt_val(nv, unit)} | {_fmt_delta(ov, nv, unit)} |"
        )
    md_lines.extend(
        [
            "",
            f"_Not: Boşta CPU sütunu `{idle_cpu_note}` ölçümünü, Cinnamon RAM ise cgroup `memory.current` değerini (yoksa Cinnamon RSS toplamını) gösterir._",
            "",
            "## 8 Senaryo Ayrıntılı Sonuçlar",
            "",
            "| # | Senaryo | Önceki (RAM/Süre) | Önceki (CPU) | Yeni (RAM/Süre) | Yeni (CPU) |",
            "|---|---|---|---|---|---|",
        ]
    )
    for idx, sr in enumerate(scenario_rows, 1):
        md_lines.append(
            f"| {idx} | {sr['label']} | {sr['old_memory']} | {sr['old_cpu']} | {sr['new_memory']} | {sr['new_cpu']} |"
        )

    hb = new_summary.get("heartbeat_check") or {}
    gui_poll = ((new_summary.get("scenarios") or {}).get("gui_idle") or {}).get("polling") or {}
    md_lines.extend(
        [
            "",
            "## Heartbeat ve Adaptif Polling Doğrulaması (Yeni Sürüm)",
            "",
            f"- Motor heartbeat (`safebox-heartbeat`, 2 sn): mevcut=`{hb.get('engine_heartbeat_exists')}`, ilerledi=`{hb.get('engine_heartbeat_advanced')}`",
            f"- Masaüstü heartbeat (`safebox-desktop-heartbeat`): mevcut=`{hb.get('desktop_heartbeat_exists')}`, ilerledi=`{hb.get('desktop_heartbeat_advanced')}`",
            f"- GUI adaptif polling: aktif=`{gui_poll.get('active_poll_interval_s')}s`, boşta=`{gui_poll.get('idle_poll_interval_s')}s`, doğrulandı=`{gui_poll.get('adaptive_verified')}`",
            "",
        ]
    )

    sim_noble = new_summary.get("disk_noble_sim")
    if sim_noble and sim_noble.get("measured"):
        md_lines.extend(
            [
                "## APT Metadata Simülasyonu (Canlı Disk Boyutundan Ayrı)",
                "",
                f"- Ubuntu 24.04 (`noble`) delta: `{sim_noble['delta']['packages']}` paket, `{sim_noble['delta']['installed_kib']/1024:.2f} MiB` `Installed-Size`",
                "",
            ]
        )

    payload = sanitize_json(
        {
            "old_label": old_label,
            "new_label": new_label,
            "old_measured": old_summary is not None,
            "old_missing_reason": old_missing_reason,
            "condition_warnings": warnings,
            "conditions": {"old": old_meta, "new": new_meta},
            "summary": summary_rows,
            "scenarios": scenario_rows,
            "heartbeat_check": hb,
            "gui_polling": gui_poll,
        },
        repo_root=REPO_ROOT,
    )
    md_text = sanitize_text("\n".join(md_lines), repo_root=REPO_ROOT)
    return payload, md_text


def main() -> int:
    parser = argparse.ArgumentParser(description="Compare SafeBox old vs new benchmark runs")
    parser.add_argument("--old-dir", default=None)
    parser.add_argument("--old-ref", default=None)
    parser.add_argument("--old-rootfs", default="/var/lib/safebox/rootfs")
    parser.add_argument("--new-dir", required=True)
    parser.add_argument("--old-label", default="Önceki sürüm")
    parser.add_argument("--new-label", default="Yeni sürüm")
    parser.add_argument("--json-out", required=True)
    parser.add_argument("--md-out", required=True)
    args = parser.parse_args()

    new_summary = _load_summary(args.new_dir)
    if new_summary is None:
        raise SystemExit(f"[ERROR] No benchmark summary found in {args.new_dir}")

    old_summary: dict[str, Any] | None = None
    old_missing_reason: str | None = None
    if args.old_dir:
        old_summary = _load_summary(args.old_dir)
        if old_summary is None:
            old_missing_reason = f"eski ölçüm dizini bulunamadı veya boş ({args.old_dir})"
    elif args.old_ref:
        old_out = os.path.join(os.path.dirname(os.path.abspath(args.new_dir)), "old_ref_run")
        old_summary, err = _build_and_run_old_ref(
            args.old_ref,
            new_summary.get("metadata") or {},
            args.old_rootfs,
            old_out,
        )
        if err:
            old_missing_reason = err
    else:
        old_missing_reason = "eski sürüm için gerçek ölçüm sağlanmadı"

    payload, md_text = build_comparison(
        old_summary=old_summary,
        new_summary=new_summary,
        old_label=args.old_label,
        new_label=args.new_label,
        old_missing_reason=old_missing_reason,
    )

    os.makedirs(os.path.dirname(os.path.abspath(args.json_out)), exist_ok=True)
    os.makedirs(os.path.dirname(os.path.abspath(args.md_out)), exist_ok=True)
    with open(args.json_out, "w", encoding="utf-8") as fh:
        json.dump(payload, fh, indent=2, ensure_ascii=False)
    with open(args.md_out, "w", encoding="utf-8") as fh:
        fh.write(md_text)
    print(f"[COMPARE] Wrote {args.json_out} and {args.md_out}")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
