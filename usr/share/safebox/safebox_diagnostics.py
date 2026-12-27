#!/usr/bin/env python3
# -*- coding: utf-8 -*-
"""Non-UI runtime diagnostics and sandbox verification runner for SafeBox."""

import glob
import os
import pwd
import shutil
import subprocess

from safebox_gui_state import allowed_cpu_count, cpu_list_count


_MESSAGES = {
    "tr": {
        "host_ready": "✓ Anında Ana Sistem Modu: bwrap ve Xephyr hazır (RootFS: {rootfs_status}).",
        "host_missing": "✗ Anında Ana Sistem Modu: Eksik gereksinimler ({missing}).",
        "rootfs_ready": "✓ RootFS: Tam ve eksiksiz kurulu.",
        "rootfs_missing": "✗ RootFS: Eksik veya hatalı kurulum (sudo safebox-setup gerekli)",
        "rootfs_state_present": "kurulu",
        "rootfs_state_absent": "kurulu değil (isteğe bağlı)",
        "proc_active_details": "✓ Arka Plan Süreci: Aktif (PID: {pid}, Mod: {mode}, Ekran: {disp}, RAM: {ram}GB, CPU: {cpu})",
        "proc_active": "✓ Arka Plan Süreci: Aktif (PID: {pid})",
        "cgroup_ok": "✓ Kaynak Sınırları: Süreç izole edilmiş Cgroup içinde.",
        "cgroup_ram_ok": "  ✓ Cgroup RAM: Seçilen değer uygulandı (memory.max={actual})",
        "cgroup_ram_bad": "  ✗ Cgroup RAM: HATALI! Beklenen: {expected}, Uygulanan: {actual}",
        "cgroup_cpu_ok": "  ✓ Cgroup CPU: Seçilen değer uygulandı (cpu.max={actual})",
        "cgroup_cpu_bad": "  ✗ Cgroup CPU: HATALI! Beklenen: {expected}, Uygulanan: {actual}",
        "cgroup_pids_info": "  ✓ Cgroup PIDs: current={current}, max={max}, events.max={events_max}",
        "cgroup_swap_info": "  ✓ Cgroup Swap/Events: swap.max={swap_max}, mem.oom={oom}, mem.oom_kill={oom_kill}",
        "cgroup_limits_err": "  ⚠ Cgroup Limitleri doğrulanamadı: {err}",
        "cpu_aff_ok": "  ✓ CPU Affinity: {count} çekirdek sınırı doğrulandı ({spec})",
        "cpu_aff_bad": "  ✗ CPU Affinity: Beklenen {expected} çekirdek, bulunan {actual} ({spec})",
        "cpu_aff_missing": "  ⚠ CPU Affinity: Cpus_allowed_list bulunamadı.",
        "cpu_aff_err": "  ⚠ CPU Affinity okunamadı: {err}",
        "cgroup_default": "✗ Kaynak Sınırları: Süreç varsayılan Cgroup'ta! ({path})",
        "cgroup_err": "⚠ Kaynak Sınırları: Cgroup doğrulanamadı ({err})",
        "ns_unreadable": "  ⚠ {name} Namespace: Okunamadı!",
        "ns_net_shared": "  ✓ {name} Namespace: PASS - Ağ bilerek paylaşıldı (NET=1).",
        "ns_isolated": "  ✓ {name} Namespace: İzole (Guest: {guest})",
        "ns_leaked": "  ✗ {name} Namespace: HOST İLE PAYLAŞILMIŞ!{suffix}",
        "ns_err": "  ⚠ {name} Namespace: Kontrol Hatası! ({err})",
        "mountinfo_leak": "  ✗ Mountinfo: Host {leak} dizini SIZMIŞ! ({root} -> {mp})",
        "mountinfo_ok": "  ✓ Mountinfo: Host özel dizinleri (/home, /root, vb.) izole.",
        "mountinfo_err": "  ⚠ Mountinfo İzolasyon: Kontrol edilemedi ({err})",
        "root_mount_ok": "  ✓ RootFS Mount: Root (/) mount tablosu doğrulandı.",
        "root_mount_bad": "  ✗ RootFS Mount: Hatalı izolasyon veya sızıntı var!",
        "host_root_mount_ok": "  ✓ Host RO Mount: /usr salt okunur ve /home yalıtımlı.",
        "host_root_mount_bad": "  ✗ Host RO Mount: Beklenen salt okunur /usr bağlaması eksik veya /home sızmış!",
        "root_mount_err": "  ⚠ Root Mount: Kontrol edilemedi ({err})",
        "fs_home_nsenter": "  ⚠ Filesystem /home: nsenter çalıştırılamadı ({err})",
        "fs_home_ok": "  ✓ Filesystem: Guest içinden /home/{user} erişilemez durumda.",
        "fs_home_leak": "  ✗ Filesystem: Guest içinden /home/{user} okunabiliyor!",
        "fs_home_err": "  ⚠ Filesystem /home: Gerçek erişim testi yapılamadı ({err})",
        "fs_dev_unreadable": "  ⚠ Filesystem /dev: okunamadı ({err})",
        "fs_dev_leak": "  ✗ Filesystem: /dev altında host donanımları (disk/gpu) okunabiliyor!",
        "fs_dev_ok": "  ✓ Filesystem: /dev izole; host disk/gpu cihazları görünmüyor.",
        "fs_dev_err": "  ⚠ Filesystem /dev: Gerçek erişim testi yapılamadı ({err})",
        "uts_unreadable": "  ⚠ UTS: Hostname okunamadı ({err})",
        "uts_ok": "  ✓ UTS: Hostname '{expected}' olarak doğrulandı.",
        "uts_bad": "  ✗ UTS: Hostname sızıntısı! Beklenen: {expected}, Bulunan: '{found}'",
        "uts_err": "  ⚠ UTS: Hostname kontrol edilemedi ({err})",
        "nnp_ok": "  ✓ Güvenlik Bayrağı: NoNewPrivs=1 etkin.",
        "nnp_bad": "  ✗ Güvenlik Bayrağı: NoNewPrivs beklenmedik değer ({val})",
        "seccomp_off": "  ✓ Seccomp BPF: PASS - Kullanıcı tercihiyle devre dışı (Seccomp={val}).",
        "seccomp_ok": "  ✓ Seccomp BPF: Filtre etkin (Seccomp=2 / FILTER).",
        "seccomp_bad": "  ✗ Seccomp BPF: Filtre etkin değil! (Seccomp={val})",
        "seccomp_err": "  ⚠ Seccomp / NoNewPrivs doğrulanamadı ({err})",
        "runtime_none": "✗ Sandbox Runtime: FAIL (Çalışan bir oturum yok)",
        "runtime_err": "✗ Arka Plan Kontrolü hatası: {err}",
        "summary": "\n[SONUÇ] PASS: {passed} | FAIL: {failed} | UNKNOWN: {unknown} (Toplam: {total} Test)",
        "ultra_err_header": "--- Ultra Detaylı Hata Listesi ---",
        "no_tests": "\n[SONUÇ] Test yapılamadı.",
        "hint_apparmor_userns": "⚠ Ubuntu/AppArmor: kernel.apparmor_restrict_unprivileged_userns=1 etkin; bwrap kısıtlanırsa 'sudo apt install apparmor-profiles && sudo cp /usr/share/apparmor/extra-profiles/bwrap-userns-restrict /etc/apparmor.d/ && sudo apparmor_parser -r /etc/apparmor.d/bwrap-userns-restrict' uygulayın.",
        "hint_debian_userns": "⚠ Debian/linux-hardened: kernel.unprivileged_userns_clone=0; Bubblewrap için 'sudo sysctl -w kernel.unprivileged_userns_clone=1' gerekir.",
        "hint_fuse_missing": "⚠ FUSE (/dev/fuse veya fusermount3) bulunamadı: SquashFS imajı unsquashfs ile diske açılacak (önerilen paketler: fuse3, squashfuse).",
        "hint_subid_missing": "⚠ /etc/subuid veya /etc/subgid içinde kullanıcı aralığı yok (Arch/minimal kurulum): Deneysel sudo Multi-UID için 'sudo usermod --add-subuids 100000-165535 --add-subgids 100000-165535 {user}' çalıştırabilirsiniz (yoksa tek-UID yedeğine düşülür).",
        "hint_no_systemd_run": "⚠ Non-systemd ortam (systemd-run bulunamadı): Cgroup v2 kapsam kısıtları (RAM/CPU/PID) uygulanamaz (güvenlik gereği fail-closed: çıkış kodu 107).",
    },
    "en": {
        "host_ready": "✓ Instant Host Mode: bwrap and Xephyr ready (RootFS: {rootfs_status}).",
        "host_missing": "✗ Instant Host Mode: Missing requirements ({missing}).",
        "rootfs_ready": "✓ RootFS: Installed and complete.",
        "rootfs_missing": "✗ RootFS: Missing or incomplete (run sudo safebox-setup).",
        "rootfs_state_present": "installed",
        "rootfs_state_absent": "not installed (optional)",
        "proc_active_details": "✓ Engine Runtime: Active (PID: {pid}, Mode: {mode}, Display: {disp}, RAM: {ram}GB, CPU: {cpu})",
        "proc_active": "✓ Engine Runtime: Active (PID: {pid})",
        "cgroup_ok": "✓ Resource Limits: Process isolated inside Cgroup scope.",
        "cgroup_ram_ok": "  ✓ Cgroup RAM: Limit enforced (memory.max={actual})",
        "cgroup_ram_bad": "  ✗ Cgroup RAM: MISMATCH! Expected: {expected}, Actual: {actual}",
        "cgroup_cpu_ok": "  ✓ Cgroup CPU: Quota enforced (cpu.max={actual})",
        "cgroup_cpu_bad": "  ✗ Cgroup CPU: MISMATCH! Expected: {expected}, Actual: {actual}",
        "cgroup_pids_info": "  ✓ Cgroup PIDs: current={current}, max={max}, events.max={events_max}",
        "cgroup_swap_info": "  ✓ Cgroup Swap/Events: swap.max={swap_max}, mem.oom={oom}, mem.oom_kill={oom_kill}",
        "cgroup_limits_err": "  ⚠ Cgroup limits could not be verified: {err}",
        "cpu_aff_ok": "  ✓ CPU Affinity: {count} cores enforced ({spec})",
        "cpu_aff_bad": "  ✗ CPU Affinity: Expected {expected} cores, found {actual} ({spec})",
        "cpu_aff_missing": "  ⚠ CPU Affinity: Cpus_allowed_list not found.",
        "cpu_aff_err": "  ⚠ CPU Affinity could not be read: {err}",
        "cgroup_default": "✗ Resource Limits: Process is outside safebox-app.scope! ({path})",
        "cgroup_err": "⚠ Resource Limits: Cgroup check failed ({err})",
        "ns_unreadable": "  ⚠ {name} Namespace: Unreadable!",
        "ns_net_shared": "  ✓ {name} Namespace: PASS - Network intentionally shared (NET=1).",
        "ns_isolated": "  ✓ {name} Namespace: Isolated (Guest: {guest})",
        "ns_leaked": "  ✗ {name} Namespace: SHARED WITH HOST!{suffix}",
        "ns_err": "  ⚠ {name} Namespace: Check error! ({err})",
        "mountinfo_leak": "  ✗ Mountinfo: Host path {leak} LEAKED! ({root} -> {mp})",
        "mountinfo_ok": "  ✓ Mountinfo: Host private directories (/home, /root, etc.) isolated.",
        "mountinfo_err": "  ⚠ Mountinfo Isolation: Unreadable ({err})",
        "root_mount_ok": "  ✓ RootFS Mount: Root (/) mount verified.",
        "root_mount_bad": "  ✗ RootFS Mount: Missing expected root isolation mount!",
        "host_root_mount_ok": "  ✓ Host RO Mount: Read-only /usr bound and /home excluded.",
        "host_root_mount_bad": "  ✗ Host RO Mount: Expected read-only /usr missing or /home exposed!",
        "root_mount_err": "  ⚠ Root Mount: Unreadable ({err})",
        "fs_home_nsenter": "  ⚠ Filesystem /home: nsenter failed ({err})",
        "fs_home_ok": "  ✓ Filesystem: Host /home/{user} is inaccessible inside guest.",
        "fs_home_leak": "  ✗ Filesystem: Host /home/{user} is readable inside guest!",
        "fs_home_err": "  ⚠ Filesystem /home: Check failed ({err})",
        "fs_dev_unreadable": "  ⚠ Filesystem /dev: unreadable ({err})",
        "fs_dev_leak": "  ✗ Filesystem: Host disk/GPU devices visible under /dev!",
        "fs_dev_ok": "  ✓ Filesystem: /dev isolated; host disk/GPU devices hidden.",
        "fs_dev_err": "  ⚠ Filesystem /dev: Check failed ({err})",
        "uts_unreadable": "  ⚠ UTS: Hostname unreadable ({err})",
        "uts_ok": "  ✓ UTS: Hostname verified as '{expected}'.",
        "uts_bad": "  ✗ UTS: Hostname leak! Expected: {expected}, Found: '{found}'",
        "uts_err": "  ⚠ UTS: Hostname check failed ({err})",
        "nnp_ok": "  ✓ Security Flag: NoNewPrivs=1 enabled.",
        "nnp_bad": "  ✗ Security Flag: Unexpected NoNewPrivs value ({val})",
        "seccomp_off": "  ✓ Seccomp BPF: PASS - Disabled by user option (Seccomp={val}).",
        "seccomp_ok": "  ✓ Seccomp BPF: Filter active (Seccomp=2 / FILTER).",
        "seccomp_bad": "  ✗ Seccomp BPF: Filter inactive! (Seccomp={val})",
        "seccomp_err": "  ⚠ Seccomp / NoNewPrivs check failed ({err})",
        "runtime_none": "✗ Sandbox Runtime: FAIL (No active running session)",
        "runtime_err": "✗ Runtime check error: {err}",
        "summary": "\n[RESULT] PASS: {passed} | FAIL: {failed} | UNKNOWN: {unknown} (Total: {total} Tests)",
        "ultra_err_header": "--- Ultra Failure Details ---",
        "no_tests": "\n[RESULT] No tests executed.",
        "hint_apparmor_userns": "⚠ Ubuntu/AppArmor: kernel.apparmor_restrict_unprivileged_userns=1 is active; if bwrap is denied, install apparmor-profiles and load /etc/apparmor.d/bwrap-userns-restrict.",
        "hint_debian_userns": "⚠ Debian/linux-hardened: kernel.unprivileged_userns_clone=0; run 'sudo sysctl -w kernel.unprivileged_userns_clone=1' for Bubblewrap.",
        "hint_fuse_missing": "⚠ FUSE (/dev/fuse or fusermount3) unavailable: SquashFS RootFS will fall back to unsquashfs extraction (install fuse3 and squashfuse).",
        "hint_subid_missing": "⚠ Missing /etc/subuid or /etc/subgid range for {user} (common on Arch/minimal installs): run 'sudo usermod --add-subuids 100000-165535 --add-subgids 100000-165535 {user}' for Multi-UID experimental sudo (falls back to single-UID otherwise).",
        "hint_no_systemd_run": "⚠ Non-systemd host (systemd-run not found): cgroup v2 scope limits (RAM/CPU/PIDs) cannot be enforced (fail-closed exit 107).",
    },
}


def _read_sysctl_file(path):
    try:
        with open(path, "r", encoding="utf-8") as fh:
            return fh.read().strip()
    except OSError:
        return None


def _has_subid_entry(path, username, uid):
    try:
        with open(path, "r", encoding="utf-8") as fh:
            uid_s = str(uid)
            for line in fh:
                line = line.strip()
                if not line or line.startswith("#"):
                    continue
                parts = line.split(":")
                if len(parts) == 3 and parts[0].strip() in (username, uid_s):
                    try:
                        if int(parts[1]) > 0 and int(parts[2]) >= 1000:
                            return True
                    except ValueError:
                        continue
    except OSError:
        return False
    return False


def _safe_current_username(uid=None):
    for env_key in ("LOGNAME", "USER", "LNAME", "USERNAME"):
        val = os.environ.get(env_key, "").strip()
        if val:
            return val
    uid_val = os.getuid() if uid is None else uid
    try:
        return pwd.getpwuid(uid_val).pw_name
    except (KeyError, OSError):
        return str(uid_val)


def collect_host_portability_hints(
    *,
    language="tr",
    proc_sys_kernel="/proc/sys/kernel",
    fuse_dev="/dev/fuse",
    subuid_path="/etc/subuid",
    subgid_path="/etc/subgid",
    which=shutil.which,
    username=None,
    uid=None,
):
    """Return distro-specific portability/kernel hints (Ubuntu/Debian/Arch/non-systemd)."""
    lang = "en" if language == "en" else "tr"
    t = lambda key, **kw: _MESSAGES[lang][key].format(**kw)
    uid_val = os.getuid() if uid is None else uid
    user = username if username is not None else _safe_current_username(uid_val)
    hints = []

    if _read_sysctl_file(os.path.join(proc_sys_kernel, "apparmor_restrict_unprivileged_userns")) == "1":
        hints.append(t("hint_apparmor_userns"))
    if _read_sysctl_file(os.path.join(proc_sys_kernel, "unprivileged_userns_clone")) == "0":
        hints.append(t("hint_debian_userns"))
    if not os.path.exists(fuse_dev) or not (which("fusermount3") or which("fusermount")):
        hints.append(t("hint_fuse_missing"))
    if not (
        _has_subid_entry(subuid_path, user, uid_val)
        and _has_subid_entry(subgid_path, user, uid_val)
    ):
        hints.append(t("hint_subid_missing", user=user))
    if not which("systemd-run"):
        hints.append(t("hint_no_systemd_run"))
    return hints


def is_isolated_rootfs_root_mount(mountinfo_text, rootfs_path):
    """Return True if the effective '/' mount in mountinfo is read-only and isolated."""
    if not isinstance(mountinfo_text, str):
        return False
    root_entry = None
    for line in mountinfo_text.splitlines():
        left, sep, right = line.partition(" - ")
        if not sep:
            continue
        left_fields = left.split()
        right_fields = right.split()
        if len(left_fields) < 6 or not right_fields:
            continue
        if left_fields[4] == "/":
            root_entry = (left_fields[3], left_fields[5].split(","), right_fields[0])
    if root_entry is None:
        return False
    root_field, mount_opts, fs_type = root_entry
    if "ro" not in mount_opts:
        return False
    if fs_type in ("fuse.squashfuse", "squashfs"):
        return True
    if root_field == "/":
        return False
    norm_root = root_field.rstrip("/")
    norm_rootfs = (rootfs_path or "").rstrip("/")
    if norm_root.endswith("/rootfs-extracted") or norm_root.endswith("/rootfs-mnt"):
        return True
    if norm_rootfs and not norm_rootfs.endswith(".squashfs") and norm_rootfs in norm_root:
        return True
    if norm_root.endswith("/safebox/rootfs"):
        return True
    return False


def run_diagnostics(
    *,
    is_ultra,
    expected_ram_gb,
    expected_cpu_cores,
    net_shared,
    seccomp_enabled=True,
    sandbox_mode="host",
    language="tr",
    query_status_fn,
    find_pid_fn,
    log_fn,
    on_complete_fn,
    cpu_count_fn=allowed_cpu_count,
    parse_cpu_list_fn=cpu_list_count,
    expected_ram_mb=None,
    cgroup_root="/sys/fs/cgroup",
    proc_root="/proc",
):
    """Run console diagnostics (`test` / `test ultra`) without importing GTK."""
    lang = "en" if language == "en" else "tr"
    t = lambda key, **kw: _MESSAGES[lang][key].format(**kw)

    tests_passed = 0
    tests_total = 0
    tests_unknown = 0
    errors = []

    try:
        for hint in collect_host_portability_hints(language=lang):
            log_fn(hint)

        # Test 1: Mode Readiness (Host RO or RootFS)
        tests_total += 1
        status_data = query_status_fn()
        active_mode = (
            status_data.get("mode")
            if isinstance(status_data, dict) and status_data.get("mode") in ("host", "rootfs")
            else sandbox_mode
        )
        rootfs_path = (
            status_data.get("rootfs_path")
            if isinstance(status_data, dict)
            else None
        ) or "/var/lib/safebox/rootfs"
        rootfs_ok = (
            status_data.get("rootfs_ok") is True
            if isinstance(status_data, dict)
            else (
                os.path.isfile(os.path.join(rootfs_path, ".safebox-rootfs-complete"))
                and (
                    os.path.isfile(os.path.join(rootfs_path, "usr/bin/xfce4-session"))
                    or os.path.isfile(os.path.join(rootfs_path, "usr/bin/startxfce4"))
                )
                and os.path.isfile(os.path.join(rootfs_path, "usr/bin/thunar"))
            )
        )
        host_mode_ok = (
            status_data.get("host_mode_ok") is True
            if isinstance(status_data, dict)
            else True
        )
        if active_mode == "host":
            if host_mode_ok:
                rootfs_status = t("rootfs_state_present" if rootfs_ok else "rootfs_state_absent")
                log_fn(t("host_ready", rootfs_status=rootfs_status))
                tests_passed += 1
            else:
                missing = (
                    ", ".join(status_data.get("host_mode_missing") or [])
                    if isinstance(status_data, dict)
                    else "bwrap/Xephyr"
                ) or "bwrap/Xephyr"
                msg = t("host_missing", missing=missing)
                log_fn(msg)
                errors.append(msg)
        else:
            if rootfs_ok:
                log_fn(t("rootfs_ready"))
                tests_passed += 1
            else:
                msg = t("rootfs_missing")
                log_fn(msg)
                errors.append(msg)

        # Test 2: SafeBox-Core running check
        tests_total += 1
        try:
            current_user = _safe_current_username()
            status_data = {}
            sandbox_pid = find_pid_fn(retries=10, status_out=status_data)

            if sandbox_pid:
                effective_ram_mb = (
                    expected_ram_mb
                    if isinstance(expected_ram_mb, int) and expected_ram_mb > 0
                    else expected_ram_gb * 1024
                )
                if status_data.get("running"):
                    if isinstance(status_data.get("ram_gb"), int):
                        expected_ram_gb = status_data["ram_gb"]
                    if isinstance(status_data.get("ram_mb"), int) and status_data["ram_mb"] > 0:
                        effective_ram_mb = status_data["ram_mb"]
                    elif isinstance(status_data.get("ram_gb"), int) and not (
                        isinstance(expected_ram_mb, int) and expected_ram_mb > 0
                    ):
                        effective_ram_mb = status_data["ram_gb"] * 1024
                    if isinstance(status_data.get("cpu_cores"), int):
                        expected_cpu_cores = status_data["cpu_cores"]
                    if isinstance(status_data.get("net"), bool):
                        net_shared = status_data["net"]
                    if isinstance(status_data.get("seccomp"), bool):
                        seccomp_enabled = status_data["seccomp"]
                    if status_data.get("mode") in ("host", "rootfs"):
                        active_mode = status_data["mode"]
                    log_fn(
                        t(
                            "proc_active_details",
                            pid=sandbox_pid,
                            mode=active_mode,
                            disp=status_data.get("display") or "?",
                            ram=expected_ram_gb,
                            cpu=expected_cpu_cores,
                        )
                    )
                else:
                    log_fn(t("proc_active", pid=sandbox_pid))
                tests_passed += 1

                # Test 3: Cgroup limits
                tests_total += 1
                try:
                    with open(
                        os.path.join(proc_root, str(sandbox_pid), "cgroup"),
                        "r",
                        encoding="utf-8",
                    ) as cgf:
                        cgroup_path = cgf.read()

                    if "safebox-app.scope" in cgroup_path:
                        log_fn(t("cgroup_ok"))
                        tests_passed += 1

                        if is_ultra:
                            tests_total += 2
                            try:
                                cgroup_lines = [
                                    line.strip()
                                    for line in cgroup_path.splitlines()
                                    if line.strip()
                                ]
                                v2_lines = [
                                    line for line in cgroup_lines if line.startswith("0::")
                                ]
                                if v2_lines:
                                    real_cgroup = cgroup_root.rstrip("/") + v2_lines[0][3:]
                                else:
                                    real_cgroup = (
                                        cgroup_root.rstrip("/")
                                        + "/unified"
                                        + cgroup_lines[0].split(":", 2)[-1]
                                    )

                                with open(f"{real_cgroup}/memory.max", "r", encoding="utf-8") as mf:
                                    actual_mem = mf.read().strip()

                                with open(f"{real_cgroup}/cpu.max", "r", encoding="utf-8") as cf:
                                    actual_cpu = cf.read().strip().split()[0]

                                expected_ram = str(effective_ram_mb * 1024 * 1024)
                                host_cores = cpu_count_fn()
                                capped_cores = min(expected_cpu_cores, host_cores)
                                expected_cpu = str(capped_cores * 100000)

                                if actual_mem == expected_ram or (
                                    actual_mem == "max" and expected_ram == "0"
                                ):
                                    log_fn(t("cgroup_ram_ok", actual=actual_mem))
                                    tests_passed += 1
                                else:
                                    log_fn(
                                        t(
                                            "cgroup_ram_bad",
                                            expected=expected_ram,
                                            actual=actual_mem,
                                        )
                                    )
                                    errors.append("Cgroup RAM mismatch.")

                                if actual_cpu == expected_cpu or (
                                    actual_cpu == "max" and expected_cpu == "0"
                                ):
                                    log_fn(t("cgroup_cpu_ok", actual=actual_cpu))
                                    tests_passed += 1
                                else:
                                    log_fn(
                                        t(
                                            "cgroup_cpu_bad",
                                            expected=expected_cpu,
                                            actual=actual_cpu,
                                        )
                                    )
                                    errors.append("Cgroup CPU mismatch.")

                                # Best-effort cgroup v2 DoS & event counters (pids.current/max/events, memory.swap.max/events)
                                try:
                                    def _read_cg(fname, default="?"):
                                        try:
                                            with open(f"{real_cgroup}/{fname}", "r", encoding="utf-8") as fh:
                                                return fh.read().strip()
                                        except OSError:
                                            return default

                                    def _kv_val(raw, key):
                                        for ln in raw.splitlines():
                                            parts = ln.split()
                                            if len(parts) >= 2 and parts[0] == key:
                                                return parts[1]
                                        return "0"

                                    pids_cur = _read_cg("pids.current")
                                    pids_lim = _read_cg("pids.max")
                                    pids_ev_max = _kv_val(_read_cg("pids.events", ""), "max")
                                    if pids_cur != "?" or pids_lim != "?":
                                        log_fn(
                                            t(
                                                "cgroup_pids_info",
                                                current=pids_cur,
                                                max=pids_lim,
                                                events_max=pids_ev_max,
                                            )
                                        )
                                    swap_lim = _read_cg("memory.swap.max")
                                    mem_ev = _read_cg("memory.events", "")
                                    if swap_lim != "?" or mem_ev:
                                        log_fn(
                                            t(
                                                "cgroup_swap_info",
                                                swap_max=swap_lim,
                                                oom=_kv_val(mem_ev, "oom"),
                                                oom_kill=_kv_val(mem_ev, "oom_kill"),
                                            )
                                        )
                                except Exception:
                                    pass

                            except Exception as exc:
                                log_fn(t("cgroup_limits_err", err=exc))
                                tests_unknown += 2
                                errors.append(f"Cgroup verification error: {exc}")

                            tests_total += 1
                            try:
                                with open(
                                    f"/proc/{sandbox_pid}/status", "r", encoding="utf-8"
                                ) as sf:
                                    status_lines = sf.readlines()
                                cpus_allowed = [
                                    line.split(":")[1].strip()
                                    for line in status_lines
                                    if line.startswith("Cpus_allowed_list")
                                ]
                                if cpus_allowed:
                                    host_cores = cpu_count_fn()
                                    capped_cores = min(expected_cpu_cores, host_cores)
                                    actual_cpu_count = parse_cpu_list_fn(cpus_allowed[0])
                                    if actual_cpu_count == capped_cores:
                                        log_fn(
                                            t(
                                                "cpu_aff_ok",
                                                count=actual_cpu_count,
                                                spec=cpus_allowed[0],
                                            )
                                        )
                                        tests_passed += 1
                                    else:
                                        log_fn(
                                            t(
                                                "cpu_aff_bad",
                                                expected=capped_cores,
                                                actual=actual_cpu_count,
                                                spec=cpus_allowed[0],
                                            )
                                        )
                                        errors.append(
                                            f"CPU Affinity mismatch: {actual_cpu_count} != {capped_cores}"
                                        )
                                else:
                                    log_fn(t("cpu_aff_missing"))
                                    tests_unknown += 1
                            except Exception as exc:
                                log_fn(t("cpu_aff_err", err=exc))
                                tests_unknown += 1
                    else:
                        msg = t("cgroup_default", path=cgroup_path.strip())
                        log_fn(msg)
                        errors.append(msg)
                except Exception as exc:
                    msg = t("cgroup_err", err=exc)
                    log_fn(msg)
                    errors.append(msg)
                    tests_unknown += 1

                # Ultra namespace and filesystem checks
                if is_ultra:
                    for ns, name in [
                        ("mnt", "Mount"),
                        ("pid", "PID"),
                        ("uts", "UTS"),
                        ("ipc", "IPC"),
                        ("user", "USER"),
                        ("net", "Network"),
                    ]:
                        tests_total += 1
                        try:
                            host_ns = os.readlink(f"/proc/self/ns/{ns}")
                            guest_proc = subprocess.run(
                                ["readlink", f"/proc/{sandbox_pid}/ns/{ns}"],
                                capture_output=True,
                                text=True,
                                timeout=2,
                            )
                            guest_ns = guest_proc.stdout.strip() if guest_proc.returncode == 0 else ""

                            if not guest_ns:
                                log_fn(t("ns_unreadable", name=name))
                                tests_unknown += 1
                                errors.append(f"{name} Namespace unreadable.")
                                continue

                            if ns == "net" and net_shared:
                                log_fn(t("ns_net_shared", name=name))
                                tests_passed += 1
                            elif host_ns != guest_ns:
                                log_fn(t("ns_isolated", name=name, guest=guest_ns.split(":")[-1][:-1]))
                                tests_passed += 1
                            else:
                                suffix = " (NET=0)" if ns == "net" else ""
                                log_fn(t("ns_leaked", name=name, suffix=suffix))
                                errors.append(f"{name} Namespace not isolated!")
                        except Exception as exc:
                            log_fn(t("ns_err", name=name, err=exc))
                            tests_unknown += 1
                            errors.append(f"{name} Namespace error: {exc}")

                    tests_total += 1
                    try:
                        with open(f"/proc/{sandbox_pid}/mountinfo", "r", encoding="utf-8") as mf:
                            mountinfo = mf.read()

                        leaks = [f"/home/{current_user}", "/root", "/mnt", "/media"]
                        leak_found = False
                        for line in mountinfo.splitlines():
                            parts = line.split()
                            if len(parts) >= 5:
                                root_path = parts[3]
                                mount_point = parts[4]
                                for leak in leaks:
                                    if root_path in (leak, f"{leak}/") or mount_point in (
                                        leak,
                                        f"{leak}/",
                                    ):
                                        leak_found = True
                                        log_fn(
                                            t(
                                                "mountinfo_leak",
                                                leak=leak,
                                                root=root_path,
                                                mp=mount_point,
                                            )
                                        )
                                        errors.append(f"Host {leak} mount leak!")

                        if not leak_found:
                            log_fn(t("mountinfo_ok"))
                            tests_passed += 1
                    except Exception as exc:
                        log_fn(t("mountinfo_err", err=exc))
                        tests_unknown += 1
                        errors.append(f"Mountinfo check error: {exc}")

                    tests_total += 1
                    try:
                        with open(f"/proc/{sandbox_pid}/mountinfo", "r", encoding="utf-8") as mf:
                            mountinfo_text = mf.read()
                        mounts = [m.split() for m in mountinfo_text.splitlines() if len(m.split()) >= 5]

                        if active_mode == "host":
                            usr_ro = any(
                                m[4] == "/usr" and "ro" in m[5].split(",")
                                for m in mounts
                            )
                            home_tmp = any(m[4] == "/home/safebox" for m in mounts)
                            if usr_ro and home_tmp:
                                log_fn(t("host_root_mount_ok"))
                                tests_passed += 1
                            else:
                                log_fn(t("host_root_mount_bad"))
                                errors.append("Host RO mount isolation check failed.")
                        else:
                            if is_isolated_rootfs_root_mount(mountinfo_text, rootfs_path):
                                log_fn(t("root_mount_ok"))
                                tests_passed += 1
                            else:
                                log_fn(t("root_mount_bad"))
                                errors.append("RootFS root mount isolation failed.")
                    except Exception as exc:
                        log_fn(t("root_mount_err", err=exc))
                        tests_unknown += 1
                        errors.append(f"Root mount check error: {exc}")

                    tests_total += 1
                    try:
                        home_access = subprocess.run(
                            ["nsenter", "-m", "-U", "-t", str(sandbox_pid), "ls", f"/home/{current_user}"],
                            capture_output=True,
                            text=True,
                            timeout=3,
                        )
                        if "nsenter:" in home_access.stderr:
                            log_fn(t("fs_home_nsenter", err=home_access.stderr.strip()))
                            tests_unknown += 1
                        elif home_access.returncode != 0:
                            log_fn(t("fs_home_ok", user=current_user))
                            tests_passed += 1
                        else:
                            log_fn(t("fs_home_leak", user=current_user))
                            errors.append("Guest can read host /home!")
                    except Exception as exc:
                        log_fn(t("fs_home_err", err=exc))
                        tests_unknown += 1

                    tests_total += 1
                    try:
                        dev_proc = subprocess.run(
                            ["nsenter", "-m", "-U", "-t", str(sandbox_pid), "ls", "/dev"],
                            capture_output=True,
                            text=True,
                            timeout=3,
                        )
                        if dev_proc.returncode != 0:
                            log_fn(t("fs_dev_unreadable", err=dev_proc.stderr.strip()))
                            tests_unknown += 1
                        else:
                            dev_access = dev_proc.stdout
                            host_devs = []
                            for block_dev in glob.glob("/sys/block/*"):
                                dev_name = os.path.basename(block_dev)
                                if not dev_name.startswith("loop") and not dev_name.startswith("ram"):
                                    host_devs.append(dev_name)
                            if os.path.exists("/dev/dri"):
                                host_devs.append("dri")

                            dev_leak = any(host_dev in dev_access.split() for host_dev in host_devs)
                            if dev_leak:
                                log_fn(t("fs_dev_leak"))
                                errors.append("/dev isolation failed!")
                            else:
                                log_fn(t("fs_dev_ok"))
                                tests_passed += 1
                    except Exception as exc:
                        log_fn(t("fs_dev_err", err=exc))
                        tests_unknown += 1

                    tests_total += 1
                    try:
                        host_proc = subprocess.run(
                            [
                                "nsenter",
                                "-m",
                                "-u",
                                "-U",
                                "-t",
                                str(sandbox_pid),
                                "cat",
                                "/proc/sys/kernel/hostname",
                            ],
                            capture_output=True,
                            text=True,
                            timeout=3,
                        )
                        if host_proc.returncode != 0:
                            log_fn(t("uts_unreadable", err=host_proc.stderr.strip()))
                            tests_unknown += 1
                        else:
                            hostname_check = host_proc.stdout.strip()
                            expected_hostname = (
                                status_data.get("hostname")
                                if isinstance(status_data, dict)
                                and isinstance(status_data.get("hostname"), str)
                                and status_data.get("hostname")
                                else "safebox-sandbox"
                            )
                            if hostname_check == expected_hostname:
                                log_fn(t("uts_ok", expected=expected_hostname))
                                tests_passed += 1
                            else:
                                log_fn(
                                    t(
                                        "uts_bad",
                                        expected=expected_hostname,
                                        found=hostname_check,
                                    )
                                )
                                errors.append(f"Hostname leak: {hostname_check}")
                    except Exception as exc:
                        log_fn(t("uts_err", err=exc))
                        tests_unknown += 1

                    tests_total += 2
                    try:
                        with open(f"/proc/{sandbox_pid}/status", "r", encoding="utf-8") as sf:
                            status_map = {}
                            for line in sf:
                                if ":" in line:
                                    k, v = line.split(":", 1)
                                    status_map[k.strip()] = v.strip()

                        no_new_privs = status_map.get("NoNewPrivs")
                        if no_new_privs == "1":
                            log_fn(t("nnp_ok"))
                            tests_passed += 1
                        else:
                            log_fn(t("nnp_bad", val=no_new_privs))
                            errors.append(f"NoNewPrivs={no_new_privs}")

                        seccomp_mode = status_map.get("Seccomp")
                        if not seccomp_enabled:
                            log_fn(t("seccomp_off", val=seccomp_mode))
                            tests_passed += 1
                        elif seccomp_mode == "2":
                            log_fn(t("seccomp_ok"))
                            tests_passed += 1
                        else:
                            log_fn(t("seccomp_bad", val=seccomp_mode))
                            errors.append(f"Seccomp inactive (Seccomp={seccomp_mode})")
                    except Exception as exc:
                        log_fn(t("seccomp_err", err=exc))
                        tests_unknown += 2
            else:
                log_fn(t("runtime_none"))
                errors.append("Sandbox is not running.")
                if is_ultra:
                    log_fn("  ⚠ Cgroup: UNKNOWN")
                    log_fn("  ⚠ Namespace: UNKNOWN")
                    log_fn("  ⚠ Filesystem: UNKNOWN")
                    log_fn("  ⚠ Hostname: UNKNOWN")
                    log_fn("  ⚠ Seccomp / NoNewPrivs: UNKNOWN")
                    tests_total += 17
                    tests_unknown += 17
        except Exception as exc:
            msg = t("runtime_err", err=exc)
            log_fn(msg)
            errors.append(msg)
            tests_unknown += 1

        if tests_total > 0:
            tests_failed = tests_total - tests_passed - tests_unknown
            log_fn(
                t(
                    "summary",
                    passed=tests_passed,
                    failed=tests_failed,
                    unknown=tests_unknown,
                    total=tests_total,
                )
            )
            if is_ultra and errors:
                log_fn(t("ultra_err_header"))
                for err in errors:
                    log_fn(err)
                log_fn("----------------------------------")
        else:
            log_fn(t("no_tests"))
    finally:
        on_complete_fn()
