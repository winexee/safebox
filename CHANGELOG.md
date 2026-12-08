# SafeBox v2.1.1

## Türkçe

- **Çekirdek Güvenlik ve İzin Sertleştirmesi (`safebox-core`):** `log_dir` (`0700`), `safebox-engine.log` (`0600` `O_NOFOLLOW | O_NONBLOCK`, UID ve `(dev, ino)` kontrolü), `runtime_dir` (`0700`; üst `$XDG_RUNTIME_DIR` dizinine dokunmadan) ve tüm çalışma zamanı dosyaları (`safebox.lock`, `safebox-stop.lock`, `safebox-core.pid`, `safebox-state.json`, `safebox-bwrap.json`, `safebox-seccomp.bpf`, kalp atışı ve `mock_*` dosyaları için `0600`) fail-closed sembolik bağlantı/FIFO reddiyle sertleştirildi.
- **`--import-file` TOCTOU ve Sembolik Bağlantı Sertleştirmesi:** Düzenli dosyaya işaret eden sembolik bağlantılar da dahil tüm sembolik bağlantılar `safebox-core` ve GUI ön kontrolünde (`lstat`) reddedildi; `(dev, ino)` ve boyut/kopya bayt kayması TOCTOU kontrolleri ile `.safebox-imported-file.tmp` (`0600`) -> `safebox-imported-file` (`0400`, `fchmod`) -> `/home/safebox/Imported/<dosya>` salt okunur bağlaması tamamlandı.
- **RootFS Kurulum ve Geri Alma Güvenliği (`safebox-setup`):** Bileşen bazlı sembolik bağlantı denetimi, genişletilmiş kritik sistem yolu koruması, sahip/izin doğrulaması, münhasır `.safebox-setup.lock` kilidi, mevcut çalışan RootFS'i koruyan atomik `rootfs -> .old -> .tmp -> rootfs` geçişi, doğrulanmış `.old` geri alma, en derin/ters sırada fail-closed alt bağlama ayrımı (`umount2`) ve deterministik `SIGHUP`/`SIGINT`/`SIGTERM` temizliği eklendi.
- **Acil Durdurma, Watchdog ve Telemetry:** `safebox-core stop` PID/`starttime` doğrulaması, ayrı engine/Xephyr watchdog durumları, `clone` ad alanı seccomp koruması, Host RO mount sertleştirmesi, açık `cgroup_error` telemetrisi, `>= 0.75s` CPU örnekleme yumuşatması, etkin profil rozeti ve Seccomp devre dışı uyarısı eklendi; exit `108` çift stderr `[HATA]` çıktısı ve GTK 4.12+ CSS yükleme uyarısı düzeltildi.
- **Çoklu Dağıtım CI, Paketleme ve Entegrasyon Testleri:** Ubuntu 24.04 / 22.04, Debian 13 (Trixie), Arch Linux (`x86_64`) ve ARM64 statik çapraz derleme CI matrisi, sıkılaştırılmış `check_version_consistency.py` ve gerçek `bwrap`/seccomp/`dbus-run-session`/`systemd-run` entegrasyon testleri (`cli_integration.rs`, `tests/test_sandbox_integration.py`) ile [`SECURITY.md`](SECURITY.md) eklendi.

## English

- **Core Runtime & Log Hardening (`safebox-core`):** Enforced strict `0700` `log_dir` / `runtime_dir` (leaving parent `$XDG_RUNTIME_DIR` permissions untouched), `0600` `O_NOFOLLOW | O_NONBLOCK` + UID/`(dev, ino)` verification on `safebox-engine.log` and all runtime artifacts (`safebox.lock`, `safebox-stop.lock`, `safebox-core.pid`, `safebox-state.json`, `safebox-bwrap.json`, `safebox-seccomp.bpf`, heartbeats, and `mock_*` files), failing closed on symlinks and FIFOs.
- **`--import-file` TOCTOU & Symlink Hardening:** Rejected all symlinks (including valid symlinks to regular files) in both `safebox-core` and GUI preflight checks (`lstat`), added `(dev, ino)` and bounded copy/post-copy size drift checks, and finalized staging from `0600` temp (`.safebox-imported-file.tmp`) to `0400` (`fchmod`) `safebox-imported-file` bound `--ro-bind` at `/home/safebox/Imported/<filename>`.
- **RootFS Setup & Rollback Security (`safebox-setup`):** Added per-component symlink inspection, expanded forbidden system path guards, ownership/permission validation, exclusive `.safebox-setup.lock` locking, atomic `rootfs -> .old -> .tmp -> rootfs` swap preserving working RootFS on failure, validated `.old` rollback, deepest/reverse-order fail-closed submount unmounting, and deterministic `SIGHUP`/`SIGINT`/`SIGTERM` cleanup.
- **Emergency Kill Switch, Watchdog & Telemetry:** Hardened `safebox-core stop` PID/`starttime` verification, separated engine/Xephyr watchdog states, seccomp `clone` namespace filtering, Host RO mount validation, explicit `cgroup_error` telemetry, `>= 0.75s` smoothed CPU sampling, active profile badge, Seccomp-off warning pill, duplicate exit-`108` stderr fix, and GTK 4.12+ `load_from_string` compatibility.
- **Multi-Distro CI, Packaging & Integration Tests:** Expanded CI across Ubuntu 24.04/22.04, Debian 13 (Trixie), Arch Linux (`x86_64`), and static ARM64 cross-compile; strengthened `check_version_consistency.py`; added real-environment `bwrap`/seccomp/`dbus-run-session`/`systemd-run` integration suites (`cli_integration.rs`, `tests/test_sandbox_integration.py`); and updated [`SECURITY.md`](SECURITY.md).

# SafeBox v2.1.0

## Türkçe

- Acil Durdurma Anahtarı (`safebox-core stop` + kilit/PID kimlik doğrulama) ve yanıt vermeyen sanal alanlar için watchdog (`engine_unresponsive`, `desktop_unresponsive`, `xephyr_dead`, `degraded` + 2 adımlı histerezis) eklendi.
- Oturum bazlı **Strict**, **Balanced** ve **Dev** tek tıklamalı güvenlik profilleri, etkin profil rozeti, Seccomp devre dışı uyarısı ve Host RO / RootFS fark açıklamaları eklendi.
- Dosyaları salt okunur ve geçici olarak SafeBox'ta açmak için `--import-file` (en fazla `256 MiB`) eklendi.
- Cgroup v2 canlı kaynak izleme (`memory.current` / `cpu.stat`, açık `cgroup_error` bildirimi ve `>= 0.75s` CPU örnekleme yumuşatma) eklendi.
- Çekirdek Rust motoru (`telemetry`, `mounts`, `import_file`, `lifecycle`) ve GUI tanılama modülü (`safebox_diagnostics.py`) modülerleştirildi; mimari belgeleri ve [`SECURITY.md`](SECURITY.md) eklendi.

## English

- Added an Emergency Kill Switch (`safebox-core stop` with flock and PID identity verification) and an unresponsive-sandbox watchdog (`engine_unresponsive`, `desktop_unresponsive`, `xephyr_dead`, `degraded` with 2-strike hysteresis).
- Added session-only **Strict**, **Balanced**, and **Dev** one-click security profiles, an active profile badge, a Seccomp-disabled warning indicator, and clear Host RO vs. RootFS mode notes.
- Added `--import-file` (up to `256 MiB`, private read-only mount) to inspect files safely inside a SafeBox session.
- Added live cgroup v2 CPU & memory telemetry (`memory.current` / `cpu.stat` with explicit `cgroup_error` surfacing and a `>= 0.75s` CPU sampling window).
- Modularized the Rust core engine (`telemetry`, `mounts`, `import_file`, `lifecycle`) and GUI diagnostics runner (`safebox_diagnostics.py`), updated documentation, and added [`SECURITY.md`](SECURITY.md).

# SafeBox v2.0.0

## Türkçe

- **Anında Salt Okunur Ana Sistem Modu (0 MB):** RootFS indirmeden başlayan geçici, salt okunur sanal alan; isteğe bağlı İzole RootFS modu korunur.
- **Hafif Masaüstü Seçimi ve Openbox Menüsü:** Otomatik seçimle birlikte Openbox, IceWM, XFCE ve Cinnamon desteği; Openbox ilk açılışta terminal, dosya yöneticisi, varsa web tarayıcısı ve oturumdan çıkış menüsü oluşturur.
- **GTK4/Libadwaita Arayüzü:** Türkçe ve İngilizce kontrol merkezi, kalıcı güvenli başlatıcı tercihleri ve RootFS kurulum akışı.
- **Performans ve Tanılama:** 50 ms Xephyr hazır olma kontrolü, asenkron GTK durum yenileme, Xephyr yazılım render ayarları, Rust release LTO/strip iyileştirmeleri ve konsolda canlı, kırmızı stderr hata çıktısı.

## English

- **Instant Host Read-Only Mode (0 MB):** An ephemeral, read-only sandbox that starts without downloading a RootFS; optional Isolated RootFS mode remains available.
- **Lightweight Desktop Selection and Openbox Menu:** Openbox, IceWM, XFCE, and Cinnamon support with automatic selection; on first launch, Openbox creates a menu for a terminal, file manager, available web browser, and exit.
- **GTK4/Libadwaita UI:** Turkish and English control center, persistent safe launcher preferences, and RootFS setup flow.
- **Performance and Diagnostics:** 50 ms Xephyr readiness polling, asynchronous GTK status refresh, Xephyr software-rendering settings, Rust release LTO/strip optimizations, and live red-highlighted stderr in the console.
