#!/usr/bin/env python3
# -*- coding: utf-8 -*-
"""Non-UI runtime diagnostics and sandbox verification runner for SafeBox."""

import getpass
import glob
import os
import subprocess

from safebox_gui_state import allowed_cpu_count, cpu_list_count


def run_diagnostics(
    *,
    is_ultra,
    expected_ram_gb,
    expected_cpu_cores,
    net_shared,
    seccomp_enabled=True,
    query_status_fn,
    find_pid_fn,
    log_fn,
    on_complete_fn,
    cpu_count_fn=allowed_cpu_count,
    parse_cpu_list_fn=cpu_list_count,
):
    """Run console diagnostics (`test` / `test ultra`) without importing GTK."""
    tests_passed = 0
    tests_total = 0
    tests_unknown = 0
    errors = []

    try:
        # Test 1: RootFS check
        tests_total += 1
        status_data = query_status_fn()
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
                and os.path.isfile(os.path.join(rootfs_path, "usr/bin/cinnamon"))
                and os.path.isfile(os.path.join(rootfs_path, "usr/bin/nemo"))
            )
        )
        if rootfs_ok:
            log_fn("✓ RootFS: Tam ve eksiksiz kurulu.")
            tests_passed += 1
        else:
            msg = "✗ RootFS: Eksik veya hatalı kurulum (sudo safebox-setup gerekli)"
            log_fn(msg)
            errors.append(msg)

        # Test 2: SafeBox-Core running check
        tests_total += 1
        try:
            current_user = getpass.getuser()
            status_data = {}
            sandbox_pid = find_pid_fn(retries=10, status_out=status_data)

            if sandbox_pid:
                if status_data.get("running"):
                    if isinstance(status_data.get("ram_gb"), int):
                        expected_ram_gb = status_data["ram_gb"]
                    if isinstance(status_data.get("cpu_cores"), int):
                        expected_cpu_cores = status_data["cpu_cores"]
                    if isinstance(status_data.get("net"), bool):
                        net_shared = status_data["net"]
                    if isinstance(status_data.get("seccomp"), bool):
                        seccomp_enabled = status_data["seccomp"]
                    log_fn(
                        f"✓ Arka Plan Süreci: Aktif (PID: {sandbox_pid}, "
                        f"Ekran: {status_data.get('display') or '?'}, "
                        f"RAM: {expected_ram_gb}GB, CPU: {expected_cpu_cores})"
                    )
                else:
                    log_fn(f"✓ Arka Plan Süreci: Aktif (PID: {sandbox_pid})")
                tests_passed += 1

                # Test 3: Cgroup limits
                tests_total += 1
                try:
                    with open(f"/proc/{sandbox_pid}/cgroup", "r", encoding="utf-8") as cgf:
                        cgroup_path = cgf.read()

                    if "safebox-app.scope" in cgroup_path:
                        log_fn("✓ Kaynak Sınırları: Süreç izole edilmiş Cgroup içinde.")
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
                                    real_cgroup = "/sys/fs/cgroup" + v2_lines[0][3:]
                                else:
                                    real_cgroup = (
                                        "/sys/fs/cgroup/unified"
                                        + cgroup_lines[0].split(":", 2)[-1]
                                    )

                                with open(f"{real_cgroup}/memory.max", "r", encoding="utf-8") as mf:
                                    actual_mem = mf.read().strip()

                                with open(f"{real_cgroup}/cpu.max", "r", encoding="utf-8") as cf:
                                    actual_cpu = cf.read().strip().split()[0]

                                expected_ram = str(expected_ram_gb * 1024**3)
                                host_cores = cpu_count_fn()
                                capped_cores = min(expected_cpu_cores, host_cores)
                                expected_cpu = str(capped_cores * 100000)

                                if actual_mem == expected_ram or (
                                    actual_mem == "max" and expected_ram == "0"
                                ):
                                    log_fn(
                                        f"  ✓ Cgroup RAM: Seçilen değer uygulandı (memory.max={actual_mem})"
                                    )
                                    tests_passed += 1
                                else:
                                    log_fn(
                                        f"  ✗ Cgroup RAM: HATALI! Beklenen: {expected_ram}, Uygulanan: {actual_mem}"
                                    )
                                    errors.append("Cgroup RAM limiti hatalı.")

                                if actual_cpu == expected_cpu or (
                                    actual_cpu == "max" and expected_cpu == "0"
                                ):
                                    log_fn(
                                        f"  ✓ Cgroup CPU: Seçilen değer uygulandı (cpu.max={actual_cpu})"
                                    )
                                    tests_passed += 1
                                else:
                                    log_fn(
                                        f"  ✗ Cgroup CPU: HATALI! Beklenen: {expected_cpu}, Uygulanan: {actual_cpu}"
                                    )
                                    errors.append("Cgroup CPU limiti hatalı.")

                            except Exception as exc:
                                log_fn(f"  ⚠ Cgroup Limitleri doğrulanamadı: {exc}")
                                tests_unknown += 2
                                errors.append("Cgroup doğrulama hatası.")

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
                                            f"  ✓ CPU Affinity: {actual_cpu_count} çekirdek sınırı doğrulandı ({cpus_allowed[0]})"
                                        )
                                        tests_passed += 1
                                    else:
                                        log_fn(
                                            f"  ✗ CPU Affinity: Beklenen {capped_cores} çekirdek, bulunan {actual_cpu_count} ({cpus_allowed[0]})"
                                        )
                                        errors.append(
                                            f"CPU Affinity yanlış: Beklenen {capped_cores} çekirdek, bulunan {actual_cpu_count}"
                                        )
                                else:
                                    log_fn("  ⚠ CPU Affinity: Cpus_allowed_list bulunamadı.")
                                    tests_unknown += 1
                            except Exception as exc:
                                log_fn(f"  ⚠ CPU Affinity okunamadı: {exc}")
                                tests_unknown += 1
                    else:
                        msg = f"✗ Kaynak Sınırları: Süreç varsayılan Cgroup'ta! ({cgroup_path.strip()})"
                        log_fn(msg)
                        errors.append(msg)
                except Exception as exc:
                    msg = f"⚠ Kaynak Sınırları: Cgroup doğrulanamadı ({exc})"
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
                                log_fn(f"  ⚠ {name} Namespace: Okunamadı!")
                                tests_unknown += 1
                                errors.append(f"{name} Namespace okunamadı.")
                                continue

                            if ns == "net" and net_shared:
                                log_fn(f"  ✓ {name} Namespace: PASS - Ağ bilerek paylaşıldı (NET=1).")
                                tests_passed += 1
                            elif host_ns != guest_ns:
                                log_fn(
                                    f"  ✓ {name} Namespace: İzole (Guest: {guest_ns.split(':')[-1][:-1]})"
                                )
                                tests_passed += 1
                            else:
                                suffix = " (KAPALI OLMASINA RAĞMEN)" if ns == "net" else ""
                                log_fn(f"  ✗ {name} Namespace: HOST İLE PAYLAŞILMIŞ!{suffix}")
                                errors.append(f"{name} Namespace izole edilmemiş!")
                        except Exception as exc:
                            log_fn(f"  ⚠ {name} Namespace: Kontrol Hatası! ({exc})")
                            tests_unknown += 1
                            errors.append(f"{name} Namespace hata: {exc}")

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
                                            f"  ✗ Mountinfo: Host {leak} dizini SIZMIŞ! ({root_path} -> {mount_point})"
                                        )
                                        errors.append(f"Host {leak} sızıntısı!")

                        if not leak_found:
                            log_fn("  ✓ Mountinfo: Host özel dizinleri (/home, /root, vb.) izole.")
                            tests_passed += 1
                    except Exception as exc:
                        log_fn(f"  ⚠ Mountinfo İzolasyon: Kontrol edilemedi ({exc})")
                        tests_unknown += 1
                        errors.append(f"Mountinfo testi hata: {exc}")

                    tests_total += 1
                    try:
                        with open(f"/proc/{sandbox_pid}/mountinfo", "r", encoding="utf-8") as mf:
                            mounts = mf.readlines()

                        root_mounts = [
                            m.split()
                            for m in mounts
                            if len(m.split()) >= 5 and m.split()[4] == "/"
                        ]
                        if root_mounts and rootfs_path in root_mounts[0][3]:
                            log_fn("  ✓ RootFS Mount: Root (/) mount tablosu doğrulandı.")
                            tests_passed += 1
                        else:
                            log_fn("  ✗ RootFS Mount: Hatalı izolasyon veya sızıntı var!")
                            errors.append("Root mount izolasyonu başarısız.")
                    except Exception as exc:
                        log_fn(f"  ⚠ RootFS Mount: Kontrol edilemedi ({exc})")
                        tests_unknown += 1
                        errors.append(f"Root mount testi hata: {exc}")

                    tests_total += 1
                    try:
                        home_access = subprocess.run(
                            ["nsenter", "-m", "-U", "-t", str(sandbox_pid), "ls", f"/home/{current_user}"],
                            capture_output=True,
                            text=True,
                            timeout=3,
                        )
                        if "nsenter:" in home_access.stderr:
                            log_fn(
                                f"  ⚠ Filesystem /home: nsenter çalıştırılamadı ({home_access.stderr.strip()})"
                            )
                            tests_unknown += 1
                        elif home_access.returncode != 0:
                            log_fn(
                                f"  ✓ Filesystem: Guest içinden /home/{current_user} erişilemez durumda."
                            )
                            tests_passed += 1
                        else:
                            log_fn(
                                f"  ✗ Filesystem: Guest içinden /home/{current_user} okunabiliyor!"
                            )
                            errors.append("Gerçek /home erişim sızıntısı!")
                    except Exception as exc:
                        log_fn(f"  ⚠ Filesystem /home: Gerçek erişim testi yapılamadı ({exc})")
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
                            log_fn(f"  ⚠ Filesystem /dev: okunamadı ({dev_proc.stderr.strip()})")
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
                                log_fn(
                                    "  ✗ Filesystem: /dev altında host donanımları (disk/gpu) okunabiliyor!"
                                )
                                errors.append("/dev gerçek erişim izolasyonu başarısız!")
                            else:
                                log_fn(
                                    "  ✓ Filesystem: /dev izole; host disk/gpu cihazları görünmüyor."
                                )
                                tests_passed += 1
                    except Exception as exc:
                        log_fn(f"  ⚠ Filesystem /dev: Gerçek erişim testi yapılamadı ({exc})")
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
                            log_fn(f"  ⚠ UTS: Hostname okunamadı ({host_proc.stderr.strip()})")
                            tests_unknown += 1
                        else:
                            hostname_check = host_proc.stdout.strip()
                            if hostname_check == "safebox-sandbox":
                                log_fn("  ✓ UTS: Hostname 'safebox-sandbox' olarak doğrulandı.")
                                tests_passed += 1
                            else:
                                log_fn(
                                    f"  ✗ UTS: Hostname sızıntısı! Beklenen: safebox-sandbox, Bulunan: '{hostname_check}'"
                                )
                                errors.append(f"Hostname sızıntısı: {hostname_check}")
                    except Exception as exc:
                        log_fn(f"  ⚠ UTS: Hostname kontrol edilemedi ({exc})")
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
                            log_fn("  ✓ Güvenlik Bayrağı: NoNewPrivs=1 etkin.")
                            tests_passed += 1
                        else:
                            log_fn(f"  ✗ Güvenlik Bayrağı: NoNewPrivs beklenmedik değer ({no_new_privs})")
                            errors.append(f"NoNewPrivs={no_new_privs}")

                        seccomp_mode = status_map.get("Seccomp")
                        if not seccomp_enabled:
                            log_fn(
                                f"  ✓ Seccomp BPF: PASS - Kullanıcı tercihiyle devre dışı (Seccomp={seccomp_mode})."
                            )
                            tests_passed += 1
                        elif seccomp_mode == "2":
                            log_fn("  ✓ Seccomp BPF: Filtre etkin (Seccomp=2 / FILTER).")
                            tests_passed += 1
                        else:
                            log_fn(f"  ✗ Seccomp BPF: Filtre etkin değil! (Seccomp={seccomp_mode})")
                            errors.append(f"Seccomp etkin değil (Seccomp={seccomp_mode})")
                    except Exception as exc:
                        log_fn(f"  ⚠ Seccomp / NoNewPrivs doğrulanamadı ({exc})")
                        tests_unknown += 2
            else:
                log_fn("✗ Sandbox Runtime: FAIL (Çalışan bir oturum yok)")
                errors.append("Sandbox başlatılamadı.")
                if is_ultra:
                    log_fn("  ⚠ Cgroup: UNKNOWN")
                    log_fn("  ⚠ Namespace: UNKNOWN")
                    log_fn("  ⚠ Filesystem: UNKNOWN")
                    log_fn("  ⚠ Hostname: UNKNOWN")
                    log_fn("  ⚠ Seccomp / NoNewPrivs: UNKNOWN")
                    tests_total += 17
                    tests_unknown += 17
        except Exception as exc:
            msg = f"✗ Arka Plan Kontrolü hatası: {exc}"
            log_fn(msg)
            errors.append(msg)
            tests_unknown += 1

        if tests_total > 0:
            tests_failed = tests_total - tests_passed - tests_unknown
            log_fn(
                f"\n[SONUÇ] PASS: {tests_passed} | FAIL: {tests_failed} | UNKNOWN: {tests_unknown} (Toplam: {tests_total} Test)"
            )
            if is_ultra and errors:
                log_fn("--- Ultra Detaylı Hata Listesi ---")
                for err in errors:
                    log_fn(err)
                log_fn("----------------------------------")
        else:
            log_fn("\n[SONUÇ] Test yapılamadı.")
    finally:
        on_complete_fn()
