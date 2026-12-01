# SafeBox v2.1.1

## Türkçe

- Acil Durdurma (`safebox-core stop` PID/başlangıç zamanı doğrulaması), ayrı engine/Xephyr watchdog durumları, `clone` ad alanı seccomp koruması, Host RO mount sertleştirmesi ve `--import-file` sınır kontrolleri eklendi.
- Canlı kaynak izlemede açık `cgroup_error` telemetrisi ve `>= 0.75s` CPU örnekleme yumuşatması sağlandı; arayüzde etkin güvenlik profili rozeti, Seccomp devre dışı uyarısı ve Host RO / RootFS mod açıklamaları iyileştirildi.
- `safebox-core` (`telemetry`, `mounts`, `import_file`, `lifecycle`) ve GUI tanılama çalıştırıcısı (`safebox_diagnostics.py`) modülerleştirildi; Snap GTK4/Libadwaita bağımlılıkları, CI ve [`SECURITY.md`](SECURITY.md) güncellendi.

## English

- Hardened Emergency Kill Switch (`safebox-core stop` PID/`starttime` verification), separated engine/Xephyr watchdog states, seccomp `clone` namespace filtering, Host RO mount validation, and `--import-file` staging checks.
- Surfaced explicit `cgroup_error` telemetry and `>= 0.75s` smoothed CPU sampling in Live Resource Monitor, alongside an active profile badge, Seccomp-off warning pill, and Host RO vs. RootFS mode notes in GTK4/Libadwaita.
- Modularized `safebox-core` (`telemetry`, `mounts`, `import_file`, `lifecycle`) and `safebox_diagnostics.py`, hardened GTK4/Libadwaita Snap & CI packaging, and added [`SECURITY.md`](SECURITY.md).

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
