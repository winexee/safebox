## Unreleased (`main` hardening & audit)

### Türkçe

- **Güvenlik İstisnası ve Kapsam Doğrulaması:** `guest-init` içinde `WEBKIT_DISABLE_SANDBOX_THIS_IS_DANGEROUS=1` ve `WEBKIT_DISABLE_DMABUF_RENDERER=1` değişkenlerinin yalnızca `/home/safebox/.local/bin/{epiphany,epiphany-browser}` sarmalayıcılarına sınırlandırıldığı (`SECURITY.md` istisna maddesi olarak) belgelendi ve `test_webkit_flags_are_scoped_to_epiphany_only` ile doğrulandı.
- **Fail-Closed RootFS ve Sinyal Kapatma:** `safebox-setup` atomik geçişinde `IN_PROGRESS_MARKER` ve `.old` yedek `symlink_metadata` kontrolleri `NotFound` / `Ok(_)` / `Err(e)` fail-closed eşleşmesine geçirildi. `safebox-core/src/lifecycle.rs` içinde sinyal kesintisinde `stop_sandbox_child` yeniden kullanılarak `SIGKILL` yükseltmesi sağlandı.
- **GUI, Benchmark ve CI/Paketleme:** `safebox_gui.py` / `safebox_gui_state.py` içine `exit 107` (cgroup v2 / `systemd-run`) için açık TR/EN açıklama eklendi; `tests/gui_smoke.py` ayar yükleme, profil değişimi, RAM/CPU/cgroup hatası, buton durumları, `exit 107` görünürlüğü ve kapanış timer temizliğiyle genişletildi. `scripts/benchmark/` varsayılan `30s` × `5` tekrar, `mean`/`median`/`p95` (`summarize_samples`) ve soğuk/sıcak GUI başlangıç ayrımıyla güncellendi. `.github/workflows/ci.yml` içine dürüst `$GITHUB_STEP_SUMMARY` (`SKIPPED` vs `PASS` ayrımı) ve Debian `.deb` kur/kaldır adımı, `release.yml` içine `dpkg-deb -c` kontrolü ve `snap/snapcraft.yaml` içine `classic` confinement açıklaması eklendi.
- **Ölçüm Ortamı ve Sonuç Özeti (Simülasyon vs Gerçek):**
  - *APT metadata simülasyonu (canlı disk boyutu değildir; `policykit-1-gnome` paketi `cinnamon` öncesinde tutuluyor, `gnome-shell` çekilmiyor):* Ubuntu 24.04 (`noble`) `698 -> 662` pkg (`-36`), `1217.36 -> 1150.12 MiB` (`-67.24 MiB` Installed-Size, `-21.78 MiB` indirme); Ubuntu 22.04 (`jammy`) `681 -> 641` pkg (`-40`), `1290.28 -> 1254.32 MiB` (`-35.97 MiB` Installed-Size, `-11.81 MiB` indirme).
  - *Canlı `gui_idle` ölçümü (`xvfb-run`, `1280x800`, 5×1s; canlı RootFS yok, diğer 7 senaryo `Ölçülmedi`):* soğuk `734.27 ms`, sıcak medyan `362.98 ms` (ort `365.52`, p95 `383.06`), RSS medyan `156328 KiB`, PSS medyan `106760 KiB`, CPU medyan `0.0%`.
  - *(Not: Önceki `Ubuntu 24.04.5 LTS VM` `d01983e` vs çalışma ağacı karşılaştırması aşağıda tarihsel kayıt olarak korunmuştur.)*

### English

- **Scoped WebKitGTK Exception:** Documented the `epiphany` / `epiphany-browser`-only `WEBKIT_DISABLE_*` wrapper exception in `SECURITY.md` and `docs/ARCHITECTURE.md`, and added `test_webkit_flags_are_scoped_to_epiphany_only`.
- **Fail-Closed RootFS & Signal Escalation:** Converted `IN_PROGRESS_MARKER` and `.old` `symlink_metadata` checks in `safebox-setup` atomic swap to explicit fail-closed `NotFound` / `Ok(_)` / `Err(e)` matching; reused `stop_sandbox_child` in `lifecycle.rs` signal exit for `SIGKILL` escalation.
- **GUI, Benchmark & CI/Packaging:** Added bilingual `exit 107` guidance in `safebox_gui.py` / `safebox_gui_state.py`; expanded `tests/gui_smoke.py`; upgraded `scripts/benchmark/` to default `30s` × `5` repeats with `mean`/`median`/`p95` and cold/warm GUI launch separation; added honest `$GITHUB_STEP_SUMMARY` reporting and Debian `.deb` build/install/remove verification to `ci.yml`, `dpkg-deb -c` check to `release.yml`, and `classic` confinement rationale comment to `snap/snapcraft.yaml`.
- **Measurements (Simulation vs Live):**
  - *APT metadata simulation (NOT live disk):* Ubuntu 24.04 (`noble`) `698 -> 662` pkgs (`-36`), `1217.36 -> 1150.12 MiB` (`-67.24 MiB` Installed-Size, `-21.78 MiB` download); Ubuntu 22.04 (`jammy`) `681 -> 641` pkgs (`-40`), `1290.28 -> 1254.32 MiB` (`-35.97 MiB` Installed-Size, `-11.81 MiB` download).
  - *Live `gui_idle` (`xvfb-run`, `1280x800`, 5×1s; no live RootFS, remaining 7 scenarios unmeasured):* cold `734.27 ms`, warm median `362.98 ms` (mean `365.52`, p95 `383.06`), RSS median `156328 KiB`, PSS median `106760 KiB`, CPU median `0.0%`.

## Unreleased (`quality/runtime-verification-and-hardening`)

### Türkçe

- **Canlı Ubuntu 24.04 & 22.04 Doğrulama ve Düzeltmeleri (AŞAMA 1–3):**
  - `safebox-core`: `mock.rs` + `mounts.rs` içine `/sys/devices/system/cpu/possible` (`0600`, salt-okunur bağlama) eklendi (`gnome-system-monitor` `lscpu` uyarısı giderildi); `SAFEBOX_RESOLUTION`, `SAFEBOX_LANG` ve `SAFEBOX_KB_LAYOUT` geçişi eklendi; `lifecycle.rs` içine Ubuntu 24.04+ AppArmor `bwrap` userns ret teşhisi ve `systemd-run` `dbus-daemon`/`Gjs-Message`/`DPMS`/GLib uyarı sınıflandırması eklendi.
  - `safebox-setup`: `language-pack-gnome-tr-base` eklendi; `STAGE2_CLEANUP_SCRIPT` ile `/usr/share/doc/*/copyright` dosyaları (`noble`: `706`, `jammy`: `682`) ve `tr*`/`en*`/`C*` yerelleştirmeleri korunarak gereksiz Stage-1 dilleri temizlendi; `du -x -sh` kullanıldı; **Ubuntu 22.04 (`jammy`)** `minbase` içinde eksik olan `/etc/hosts` dosyası için fail-closed `ensure_etc_hosts_mountpoint` eklendi (3 birim testi).
  - `guest-init`: İç içe `bwrap`/WebKitGTK 6.0 çökmesini önlemek için `WEBKIT_DISABLE_SANDBOX_THIS_IS_DANGEROUS=1` ve `WEBKIT_DISABLE_DMABUF_RENDERER=1` aktarıldı; `Yaru-dark`/`Yaru` otomatik tema seçimi (yoksa `Adwaita`) GTK3/GTK4 ve Cinnamon `dconf` ayarlarına uygulandı.
- **Benchmark Altyapısı ve Otomatik Eski/Yeni Karşılaştırma (AŞAMA 4–5):** `bench_common.py`, `bench_session.py` (izole `HOME`/`XDG_*` ve dinamik `Xvfb` altında 8 senaryolu canlı runner, `safebox-app.scope` cgroup yerleşimi, `/proc/<pid>/comm` takibi, 2s motor heartbeat ve 10s/2s adaptif polling kontrolü), `compare_versions.py` (maskelenmiş `comparison.json` + `comparison.md`), `bench_disk.sh` (`--simulate-jammy`, `--simulate-distro`, `signed-by` keyring düzeltmesi, `libgtk-3-0t64` gösterimi) ve `tests/test_benchmark_suite.py` (6 birim testi) eklendi.
  - *Gerçek Ubuntu 24.04.5 LTS VM karşılaştırması (`d01983e` vs güncel çalışma ağacı, `1280x800`, `6s`, `net=0`):* RootFS `1262.37 -> 1249.29 MiB` (`-13.08 MiB`, `678 -> 715` paket — gerçek kurulumda `network-manager-gnome` OR bağımlılığı nedeniyle `gnome-shell` çekildiği için tam disk kazancı sınırlandı); GUI boşta `141.07 -> 141.58 MiB` (`0.333% -> 0.000%` CPU); Cinnamon boşta `cg 317.05 -> 331.41 MiB` (`PSS 443.68 -> 457.34 MiB`, `0.81% -> 0.86%` CPU); sağlıklı oturum açılışı `165.2 -> 112.0 ms`.
- **Paketleme ve 13 Maddelik Güvenlik Doğrulaması (AŞAMA 6–7):** `debian/control` içinde `dbus-daemon` → `dbus-daemon | dbus` (Ubuntu 22.04 uyumu), `packaging/arch/PKGBUILD` içinde `'debootstrap'` → `optdepends` (Host modu `debootstrap` gerektirmez). İzole VM'de `safebox_2.1.1-1_amd64.deb` (`404 KB`) derlendi, kuruldu (`APT_CHECK_OK`) ve temiz kaldırıldı (`DEB_REMOVE_CLEAN_OK`). 13/13 güvenlik maddesi (Host RO, `/home`, X11, GPU, 6 namespace, `Seccomp: 2`, Cgroup v2 limitleri, watchdog, Acil Durdurma, symlink/TOCTOU, `--import-file`, atomik RootFS, `/etc/xdg/autostart` maskeleme) **PASS**.

### English

- **Live Ubuntu 24.04 & 22.04 Verification & Fixes (Stages 1–3):**
  - `safebox-core`: Added `/sys/devices/system/cpu/possible` (`0600`, read-only bind) in `mock.rs` + `mounts.rs`, forwarded validated `SAFEBOX_RESOLUTION`, `SAFEBOX_LANG`, and `SAFEBOX_KB_LAYOUT`, and added Ubuntu 24.04+ AppArmor `bwrap` userns denial diagnostics plus refined `systemd-run` log classification in `lifecycle.rs`.
  - `safebox-setup`: Added `language-pack-gnome-tr-base`, preserved `/usr/share/doc/*/copyright` (`706` on `noble`, `682` on `jammy`) and `tr*`/`en*`/`C*` locales in `STAGE2_CLEANUP_SCRIPT`, switched `dir_human_size()` to `du -x -sh`, and added fail-closed `ensure_etc_hosts_mountpoint` (fixing missing `/etc/hosts` in Ubuntu 22.04 `jammy` `minbase` that blocked `bwrap` launch).
  - `guest-init`: Exported `WEBKIT_DISABLE_SANDBOX_THIS_IS_DANGEROUS=1` and `WEBKIT_DISABLE_DMABUF_RENDERER=1` (fixing Epiphany/WebKitGTK nested `bwrap` crashes) and configured `Yaru-dark`/`Yaru` (fallback `Adwaita`) across GTK3, GTK4, and Cinnamon `dconf`.
- **Benchmark Suite & Automated Version Comparison (Stages 4–5):** Added `bench_common.py`, `bench_session.py` (isolated 8-scenario live runner placing guest apps inside `safebox-app.scope`, exact `/proc/<pid>/comm` tracking, 2s heartbeat & 10s/2s adaptive polling verification), `compare_versions.py` (sanitized JSON + Markdown reports with zero `/home/<user>` leaks), `bench_disk.sh` (`--simulate-jammy`, `--simulate-distro`, `signed-by` keyring fix, `libgtk-3-0t64` display), and `tests/test_benchmark_suite.py`.
  - *Real Ubuntu 24.04.5 LTS VM comparison (`d01983e` vs working tree, `1280x800`, `6s`, `net=0`):* RootFS `1262.37 -> 1249.29 MiB` (`-13.08 MiB`, `678 -> 715` pkgs — real builds pulled `gnome-shell` via `network-manager-gnome`'s OR dependency, offsetting package-list savings); GUI idle `141.07 -> 141.58 MiB` (`0.333% -> 0.000%` CPU); Cinnamon idle `cg 317.05 -> 331.41 MiB` (`PSS 443.68 -> 457.34 MiB`, `0.81% -> 0.86%` CPU); healthy session startup `165.2 -> 112.0 ms`.
- **Packaging & 13-Point Security Regression (Stages 6–7):** Changed `dbus-daemon` to `dbus-daemon | dbus` in `debian/control` and moved `'debootstrap'` to `optdepends` in `packaging/arch/PKGBUILD`. Built, installed, and cleanly removed `safebox_2.1.1-1_amd64.deb` (`404 KB`) in an isolated Ubuntu 24.04 VM. All 13/13 security checks passed.

## Previous Unreleased (`perf/rootfs-runtime-optimization`)

### Türkçe

- **Çalışma Zamanı ve Yalıtım Düzeltmeleri (Paket 1):** `dbus-daemon` ön kontrolü ve çıkış `127` için eksik araç adı raporlaması eklendi; Host RO modunda `/etc/xdg/autostart` `tmpfs` ile maskelendi; `openbox-session` yerine düz arka plan + panel/terminal fallback kullanan yalın `openbox --sm-disable --startup` yolu düzenlendi; Xephyr `-noreset` ve normal kullanıcı kapanış ayrımı iyileştirildi; `stderr` günlüğü `[INFO]`/`[WARN]`/`[ERROR]` olarak sınıflandırıldı.
- **GTK4/Libadwaita Görsel ve Polling İyileştirmeleri (Paket 2):** Açılır menü (`popover`) dış kutusu saydamlaştırıldı, tema belirteçleri (`@window_bg_color`, `@card_bg_color`, `@popover_bg_color`, `Adw.ColorScheme.DEFAULT`) kullanıldı, `Sanal alan modu` satır kırpılması düzeltildi ve boşta adaptif polling (`10 sn` + dosya imzası atlama; aktifken `2 sn`) eklendi.
- **RootFS Disk, Çalışma Zamanı ve Benchmark (Paket 3):** `cinnamon-core` yerine minimal doğrudan Cinnamon 2D paket listesi (`ROOTFS_DESKTOP_PACKAGES`), `fonts-noto -> fonts-dejavu-core` (+ `fonts-liberation`), `tumbler` kaldırma, `/etc/dpkg/dpkg.cfg.d/01-safebox-nodoc` (`tr*`/`en*`/`C*` ve `/usr/share/i18n` korunarak), `debootstrap --components=main`, `apt-get update -o Acquire::Languages=none` uygulandı (Ubuntu 24.04 `noble` simülasyonunda `696 -> 656` paket, `-81.52 MiB` `Installed-Size`, `-25.07 MiB` indirme). `mock.rs` `/proc/sys/kernel/random/uuid` önceliği, `telemetry.rs` tek okumalı `/proc/<pid>/stat`, `lifecycle.rs` adaptif `50ms`/`150ms` bekleme, `guest-init` `NO_AT_BRIDGE=1` / saf Bash `.desktop` / tek `dconf load` iyileştirmeleri ve `scripts/benchmark/` betikleri eklendi.
- **Paketleme ve Dokümantasyon (Paket 4):** `debian/control` içinde `debootstrap` `Depends` -> `Suggests` yapıldı (`safebox-setup` eksikse `--no-install-recommends` ile otomatik kurar), `dbus-daemon` tüm paketleme tanımlarında korundu; Snap içinde `debootstrap` korunup `-scripts` `prime` listesinden çıkarıldı; `README.md`, `README.en.md` ve `docs/ARCHITECTURE.md` güncellendi. *(Not: Canlı RootFS ve Cinnamon 2D çalışma zamanı ölçümleri, bu ortamda `debootstrap` ve yazılabilir `/tmp/.X11-unix` olmadığı için gerçek Ubuntu 24.04 masaüstünde çalıştırılmak üzere açık bırakıldı.)*

### English

- **Runtime & Isolation Fixes (Package 1):** Added `dbus-daemon` preflight checks and explicit exit-`127` missing-tool diagnostics; masked host `/etc/xdg/autostart` with `tmpfs` in Host RO mode; switched Openbox fallback to plain `openbox --sm-disable --startup` with solid background and panel/terminal fallback; added Xephyr `-noreset` and normal user-close classification; structured `stderr` logging (`[INFO]`/`[WARN]`/`[ERROR]`).
- **GTK4/Libadwaita UI & Idle Polling (Package 2):** Made outer popover containers transparent, adopted Libadwaita theme color tokens (`@window_bg_color`, `@card_bg_color`, `@popover_bg_color`, `Adw.ColorScheme.DEFAULT`), fixed `Sandbox mode` combo truncation, and implemented adaptive idle polling (`10s` with stat fingerprint skip when idle vs `2s` active).
- **RootFS Disk, Runtime & Benchmarks (Package 3):** Replaced `cinnamon-core` with direct minimal Cinnamon 2D packages (`ROOTFS_DESKTOP_PACKAGES`), switched `fonts-noto` to `fonts-dejavu-core` alongside `fonts-liberation`, removed XFCE `tumbler`, added `/etc/dpkg/dpkg.cfg.d/01-safebox-nodoc` (preserving `tr*`/`en*`/`C*` and `/usr/share/i18n`), narrowed Stage 1 `debootstrap` to `--components=main`, and added `-o Acquire::Languages=none` (Ubuntu 24.04 `noble` apt simulation: `696 -> 656` pkgs, `-81.52 MiB` `Installed-Size`, `-25.07 MiB` download). Optimized `mock.rs` (`/proc/sys/kernel/random/uuid` first), `telemetry.rs` (single-read zero-`Vec` `/proc/<pid>/stat`), `lifecycle.rs` (adaptive `50ms`/`150ms` monitor sleep), `guest-init` (`NO_AT_BRIDGE=1`, pure-Bash `.desktop` parsing, single `dconf load`), and added `scripts/benchmark/`.
- **Packaging & Docs (Package 4):** Moved `debootstrap` from `Depends` to `Suggests` in `debian/control` (`safebox-setup` auto-installs missing deps with `--no-install-recommends`), ensured `dbus-daemon`/`dbus` coverage across packaging targets, kept `debootstrap` in Snap while excluding `-scripts` from `prime`, and updated `README.md`, `README.en.md`, and `docs/ARCHITECTURE.md`. *(Note: live RootFS build and live Cinnamon 2D runtime benchmarks remain unmeasured in this sandboxed environment without `debootstrap` or writable `/tmp/.X11-unix`.)*

# SafeBox v2.2.0

## Türkçe

- **Gömülü Snap'siz SquashFS RootFS (`scripts/build-rootfs.sh` & `safebox-core`):** Ek indirme gerektirmeyen Debian Bookworm tabanlı `rootfs.squashfs` imajı (koyu `Arc-Dark` + `Papirus-Dark` temalı **Cinnamon 5.6** ve **XFCE 4.18**, saf `.deb` **Firefox ESR**, `mousepad`, `ristretto`, `xarchiver`, `qpdfview`, `galculator`, `xfce4-taskmanager`) eklendi. `/dev/fuse` varsa `squashfuse` ile sıfır kopyayla bağlanır, yoksa `unsquashfs` yerel önbellek yedeğine düşer.
- **Masaüstü Menüsü, Xephyr Uyumu ve Yedek Oturum:** GUI masaüstü seçimi **Cinnamon** ve **XFCE** olarak sadeleştirildi; `rootfs.squashfs` mevcut olduğunda varsayılan mod `rootfs` olarak açılır, `host` modunda kurulu olmayan masaüstü seçildiğinde ise koyu `xterm` + üst `tint2` + Openbox yedeğine düşer. Yazılımsal OpenGL (`llvmpipe`, `vblank_mode=0`) ve `0700` `XDG_RUNTIME_DIR` ile Xephyr oturum kararlılığı güçlendirildi.
- **Debian Paketleme ve Yayın CI:** `debian/` ve `release.yml` içine `rootfs.squashfs` gömme, `zstd` paketleme ve `< 2 GiB` GitHub Release boyut sınırı doğrulaması eklendi.

## English

- **Embedded Zero-Snap SquashFS RootFS (`scripts/build-rootfs.sh` & `safebox-core`):** Added a pre-baked Debian Bookworm `rootfs.squashfs` image featuring dark-themed (`Arc-Dark` + `Papirus-Dark`) **Cinnamon 5.6** and **XFCE 4.18**, native `.deb` **Firefox ESR**, and lightweight daily utilities, mounted on demand via `squashfuse` with an offline `unsquashfs` cache fallback.
- **Simplified Desktop Menu, Xephyr Tuning & Host Fallback:** Streamlined GUI desktop choices to **Cinnamon** and **XFCE**, defaulting to Isolated RootFS when `rootfs.squashfs` is bundled while preserving a dark `xterm` + top `tint2` + Openbox fallback in Instant Host mode. Tuned software OpenGL (`llvmpipe`, `vblank_mode=0`) and `0700` `XDG_RUNTIME_DIR` handling for Xephyr.
- **Debian Packaging & Release CI:** Updated `debian/` and `release.yml` to embed `rootfs.squashfs` with fast `zstd` packaging and enforce the `< 2 GiB` GitHub Release asset limit.

# SafeBox v2.1.4

## Türkçe

- **Masaüstü ve Kaynak Algılama:** Guest command path doğrulaması düzeltildi; Host modunda üst tint2 paneli, Apps/Terminal/Files başlatıcıları ve XBM arka planı çalışır. GUI çözünürlük, CPU ve RAM seçeneklerini ana sistem donanımına göre sınırlar.
- **Paket ve CI:** Wallpaper Debian paketine dahil edildi; canlı bwrap masaüstü test fixture'ına `mktemp`, `ln` ve `rm` araçları eklendi.

## English

- **Desktop & Resource Detection:** Fixed guest command-path validation; Host mode now starts the top tint2 panel, Apps/Terminal/Files launchers, and XBM wallpaper. GUI resolution, CPU, and RAM choices are bounded by detected host hardware.
- **Package & CI:** Included the wallpaper in the Debian package and added `mktemp`, `ln`, and `rm` to the live bwrap desktop-test fixture.

# SafeBox v2.1.3

## Türkçe

- **Saat Dilimi Aktarımı (`mounts.rs`):** Hem `host` hem `rootfs` modlarında ana sistem `/etc/localtime` ve `/etc/timezone` dosyaları salt-okunur bağlanıyor, `TZ` ortam değişkeni aktarılıyor; `tint2` saati artık yerel saat dilimiyle eşleşiyor.
- **Openbox & `tint2` Masaüstü Deneyimi (`guest-init`):** `tint2rc` paneline `PPTSC` ile tıklanabilir **Terminal** ve **Files** düğmeleri eklendi, açılışta `xterm` otomatik başlatılıyor, `debian-menu.xml` uyarısını kaldıran `$HOME/.config/openbox/rc.xml` ve `pcmanfm` için `$HOME/.config/libfm/libfm.conf` (`terminal=xterm`) üretiliyor.
- **GUI Hata Diyaloğu & Log Sınıflandırması:** Sıfırdan farklı kapanışlarda log paneli kapalı olsa bile `Adw.MessageDialog` (`Gtk.MessageDialog` fallback'li) hata penceresi gösteriliyor; `lifecycle.rs` içinde `tint2:` bilgi/uyarı satırları doğru sınıflandırılıyor.
- **Çoklu Dağıtım Bağımlılıkları:** `packaging/arch/PKGBUILD` ve `snap/snapcraft.yaml` içine `tint2`, `pcmanfm`, `xterm` ve X11 yardımcı paketleri eklendi.

## English

- **Timezone Forwarding (`mounts.rs`):** Read-only bind-mounted host `/etc/localtime` and `/etc/timezone` (with `TZ` forwarding) in both `host` and `rootfs` modes so guest clocks match local time.
- **Openbox & `tint2` UX (`guest-init`):** Added clickable **Terminal** and **Files** buttons (`PPTSC`) to `tint2rc`, auto-launched `xterm` after panel startup, generated `$HOME/.config/openbox/rc.xml` without `debian-menu.xml`, and configured `$HOME/.config/libfm/libfm.conf` with `terminal=xterm`.
- **GUI Error Dialog & Log Classification:** Added a user-facing error dialog (`Adw.MessageDialog` with `Gtk.MessageDialog` fallback) on non-zero sandbox exits and fixed `tint2:` stderr classification (including ANSI-prefixed lines) in `lifecycle.rs`.
- **Cross-Distro Dependencies:** Added `tint2`, `pcmanfm`, `xterm`, and X11 helper packages to `packaging/arch/PKGBUILD` and `snap/snapcraft.yaml`.

# SafeBox v2.1.2

## Türkçe

- **Paket Bağımlılıkları (`debian/control`):** `tint2`, `pcmanfm`, `xterm` ve `x11-xserver-utils` (`xsetroot`, `xrandr`) `Depends` listesine taşındı/eklendi; `sudo apt install ./safebox_2.1.2-1_amd64.deb` ile Openbox görev çubuğu, arka plan ve çalışan terminal otomatik kurulur.
- **Terminal Önceliği ve Openbox Başlangıcı (`guest-init`):** Ubuntu'da `x-terminal-emulator` → `ptyxis` izolasyon hatasından kaçınmak için terminal öncelik sırası `xterm → xfce4-terminal → lxterminal → mate-terminal → x-terminal-emulator` olarak güncellendi. `openbox-session` fallback yolunda da `/tmp/.guest-openbox-startup.sh` çalışması için `autostart` dosyası oluşturuldu.

## English

- **Debian Package Dependencies (`debian/control`):** Moved/added `tint2`, `pcmanfm`, `xterm`, and `x11-xserver-utils` (`xsetroot`, `xrandr`) to `Depends` so the Openbox taskbar, background, file manager menu item, and a working terminal install automatically with `sudo apt install ./safebox_2.1.2-1_amd64.deb`.
- **Terminal Priority & Openbox Startup (`guest-init`):** Prioritized `xterm → xfce4-terminal → lxterminal → mate-terminal → x-terminal-emulator` to avoid `ptyxis` bus/AppArmor failures inside isolated `bwrap` namespaces, and added an `autostart` fallback so `openbox-session` also invokes `/tmp/.guest-openbox-startup.sh`.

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
