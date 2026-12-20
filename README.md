# 🛡️ SafeBox - Geçici Konteyner Masaüstü (Varsayılan: Salt Okunur Ana Sistem)

[![License: MIT](https://img.shields.io/badge/License-MIT-yellow.svg)](https://opensource.org/licenses/MIT)
[![Ubuntu](https://img.shields.io/badge/Ubuntu-24.04%20LTS-orange.svg)](https://ubuntu.com/)
[![Release](https://img.shields.io/badge/Release-v2.2.0-brightgreen.svg)](https://github.com/winexee/safebox/releases)
[![Rust](https://img.shields.io/badge/Rust-1.82+-black.svg)](https://www.rust-lang.org/)
[![Python](https://img.shields.io/badge/Python-3.8+-blue.svg)](https://www.python.org/)
[![Bash](https://img.shields.io/badge/Bash-5.0+-red.svg)](https://www.gnu.org/software/bash/)
[![safebox](https://snapcraft.io/safebox/badge.svg)](https://snapcraft.io/safebox)

🌐 **[English Documentation (README.en.md)](README.en.md)** | 🏗️ **[Mimari ve Geliştirici Rehberi (docs/ARCHITECTURE.md)](docs/ARCHITECTURE.md)** | 🛡️ **[Güvenlik Politikası (SECURITY.md)](SECURITY.md)**

SafeBox, Linux üzerinde şüpheli dosyaları incelemek, güvenli ortamda gezinmek ve ana sistem dosya yapısını korumak için geliştirilmiş, **Rust** çekirdekli ve **Bubblewrap** tabanlı bir **konteyner (namespace)** sanal alanıdır.

**v2.2.0:** Ek indirme gerektirmeyen, Snap içermeyen gömülü Debian Bookworm `rootfs.squashfs` imajı (koyu temalı Cinnamon ve XFCE, saf `.deb` Firefox ESR ve temel günlük uygulamalar) ile `squashfuse`/`unsquashfs` çalışma zamanı desteği eklendi; masaüstü menüsü Cinnamon ve XFCE olarak sadeleştirildi ve Host modunda koyu temalı Openbox + `tint2` yedek oturumu iyileştirildi.

> ⚠️ **UYARI - İzolasyon Sınırları:** SafeBox bir "Sanal Makine (VM)" DEĞİLDİR. Tam donanım izolasyonu sağlamaz ve çekirdeği ana sistemle paylaşır. GPU düğümleri (`/dev/dri`, `/dev/nvidia*`) ve ana sistem `:0` X11 soketi aktarılmaz. Salt Okunur Ana Sistem modu seçili sistem yollarını salt okunur bağlar; ev dizini (`/home/safebox`), `/tmp`, `/var` ve `/run` Xephyr (`-nolisten tcp`) içinde geçicidir.

---

## ✨ Temel Özellikler & Çok Dilli Mimari

### 🔒 Güvenlik & Yerel İkililer (Rust)
* **Rust Çekirdek Motoru (`crates/safebox-core`):** Sıfır harici crate bağımlılığı ile derlenen (`--offline --locked`) yerel ikili; `config`, `mounts`, `seccomp`, `import_file`, `lifecycle`, `telemetry`, `mock` ve `sys` modülleriyle `flock` kilit yönetimi, `0700` çalışma zamanı/günlük dizinleri (üst `$XDG_RUNTIME_DIR` dizinine dokunmadan), `0600` `O_NOFOLLOW` çalışma zamanı dosyaları, sinyal tuzakları, `Xephyr` yaşam döngüsü, `--exec-bwrap` FD 7/8 köprüsü, `bwrap` yürütmesi ve `status --json` durum sözleşmesini yönetir.
* **Rust RootFS Kurulumu (`crates/safebox-setup`):** Bileşen bazlı sembolik bağlantı reddi, sahip (`uid == euid`) ve yazma izni doğrulaması, münhasır `.safebox-setup.lock` kilidi, mevcut çalışan RootFS'i koruyan atomik `rootfs -> .old -> .tmp -> rootfs` geçişi, doğrulanmış `.old` geri alma, en derin/ters sırada fail-closed alt bağlama (`umount2`) ayrımı ve `SIGHUP`/`SIGINT`/`SIGTERM` temizliği sunar.
* **Sanal Alan Modları ve Masaüstleri:** Varsayılan Anında Ana Sistem modu RootFS indirmeden başlar; Tam İzole RootFS gelişmiş seçenek olarak kalır. Masaüstü seçimi Otomatik (Openbox, IceWM, XFCE, Cinnamon) veya belirli bir oturum olabilir.
* **Namespace İzolasyonu:** Bubblewrap ile User, PID, UTS, IPC, Cgroup (`--unshare-cgroup-try`) ve isteğe bağlı Network namespace'leri ayrılır.
* **Seccomp BPF Koruması:** Doğrudan Rust çekirdeği tarafından `x86_64` ve `aarch64` için üretilen klasik BPF filtresi (`seccomp.rs`) varsayılan olarak aktiftir; `unshare`, `setns`, `mount`, `bpf`, `userfaultfd`, `io_uring_*`, `kexec_load`, `keyctl` ve `ptrace` gibi tehlikeli çekirdek çağrılarını `-EPERM` ile, `clone` ad alanı bayraklarını `-EPERM` ile ve `clone3` çağrısını `-ENOSYS` ile engeller.
* **Sınırlandırılmış Kaynaklar:** Cgroup v2 (`systemd-run --user --scope`) ve `taskset` ile maksimum CPU ve RAM kullanım limiti fail-closed olarak uygulanır (`exit 107`).
* **Acil Durdurma Anahtarı (Emergency Kill Switch):** `safebox-core stop` ile `safebox-stop.lock` kilidi alınır, `/proc/<pid>` yürütülebilir adı, `starttime`, `cmdline` ve `safebox-app.scope` doğrulaması yapılarak çalışan sanal alan durdurulur (`SIGTERM` -> `SIGKILL`).
* **Yanıt Vermeyen Sanal Alan Watchdog'u:** Motor ve Xephyr masaüstü kalp atışlarını ayrı izler (`15s` / `20s`), 2 adımlı histerezis ile takılmalarda kurtarma seçeneği sunar (veri kaybını önlemek için sessiz otomatik kapatma yapmaz).
* **Tek Tıklamalı Güvenlik Profilleri:** Strict, Balanced ve Dev profilleriyle oturum bazlı güvenlik ayarlarını hızlıca seçin; Genel Bakış'ta etkin profili görün (izinler `settings.json` içine asla kaydedilmez).
* **Canlı Kaynak İzleme:** Cgroup v2 `memory.current` ve `cpu.stat` üzerinden CPU/bellek kullanımını izleyin; telemetry kullanılamıyorsa açık `cgroup_error` hatası bildirilir.
* **Dosya İçe Aktarma (`--import-file`):** En fazla `256 MiB` boyutlu tek bir düzenli dosyayı (`16 MiB` boş disk payı, `O_NOFOLLOW | O_NONBLOCK`, `(dev, ino)` ve boyut kayması TOCTOU denetimiyle) önce `0600` geçici aşamadan geçirip `0400` salt okunur hazırlayarak `/home/safebox/Imported/<dosya>` yoluna `--ro-bind` ile aktarır (sembolik bağlantılar ve FIFO'lar reddedilir).

### 🖥️ Kullanıcı Deneyimi (Python/GTK4 + Libadwaita + Bash)
* **SafeBox Masaüstü (`safebox_gui.py`, `safebox_gui_state.py`, `safebox_diagnostics.py`):** GTK4 ve Libadwaita (`>= 1.4`) ile oluşturulmuş, Koyu/Açık/Sistem tema destekli Türkçe/İngilizce arayüzde RAM/CPU sınırlarını, Seccomp, ağ, ses ve paylaşım izinlerini yönetin; `safebox-core status --json` üzerinden engellemesiz (non-blocking) canlı durumu izleyin.
* **Masaüstü Oturumu (`guest-init`):** Hafif Bash başlatıcısı izole D-Bus içinde seçilen masaüstünü veya otomatik olarak en hafif kurulu oturumu açar.

### 📦 Standart İçerik (RootFS)
* **Epiphany:** Web tarayıcısı
* **Nemo:** Dosya yöneticisi
* **GNOME Terminal:** Komut satırı
* **Gedit:** Metin düzenleyici
* **GNOME System Monitor:** Kaynak takibi

---

## 📋 Desteklenen Dağıtımlar ve Mimariler

| Hedef | Durum | Notlar |
|-------|-------|--------|
| **Ubuntu 24.04 LTS+** | Tam Destek | Tam çalışma zamanı, cgroup v2 ve GTK4/Libadwaita (`Adw >= 1.4`) arayüzü. Kaynaktan derleme için Rust `1.82+` gerekir (apt `rustc` `<= 1.75` ise `rustup` kullanın). |
| **Ubuntu 22.04 LTS** | Çekirdek / CLI | `safebox-core`, `safebox-setup`, `bwrap` ve Seccomp tam çalışır; ancak sistem deposundaki `gir1.2-adw-1` (`1.1.7`), `SafeBoxGUI` için gereken `>= 1.4` API'lerini sağlamadığından yerel GUI sınırlıdır. |
| **Debian 13 (Trixie)+** | Tam Destek | Yerel `rustc 1.85.1` (`>= 1.82` MSRV) ve `gir1.2-adw-1 1.7.6` (`>= 1.4`) ile tam derleme ve arayüz desteği. Debian 12 (Bookworm) yerel `rustc 1.63` ve `Adw 1.2.2` sürümleriyle uyumsuzdur. |
| **Arch Linux (`x86_64`)** | Desteklenir | Resmi `[core]` / `[extra]` paketleriyle tam destek (`debootstrap` resmi `[extra]` deposundadır; `librsvg` ve `python-cairo` gerekir). Bkz. [`packaging/arch/PKGBUILD`](packaging/arch/PKGBUILD). |
| **ARM64 (`aarch64`)** | Yalnızca Statik Çapraz Derleme | `safebox-core` (Seccomp cBPF dahil) ve `safebox-setup` CI üzerinde `aarch64-unknown-linux-gnu` için statik olarak derlenir ve `clippy` denetiminden geçer; **canlı ARM64 çalışma zamanı henüz doğrulanmamıştır**. |

---

## 🚀 Derleme ve Kurulum

### Hazır `.deb` Paketi ile Kurulum (Önerilen)

Ubuntu 24.04+ / Debian 13 (Trixie)+ (`amd64`) için hazır `.deb` paketini doğrudan indirebilirsiniz:

- **İndir:** [`safebox_2.2.0-1_amd64.deb`](https://github.com/winexee/safebox/releases/download/v2.2.0/safebox_2.2.0-1_amd64.deb) · [`SHA256SUMS`](https://github.com/winexee/safebox/releases/download/v2.2.0/SHA256SUMS) · [Tüm sürümler (`v2.2.0`)](https://github.com/winexee/safebox/releases/tag/v2.2.0)

```bash
# (İsteğe bağlı) İndirilen paketin SHA-256 bütünlük doğrulaması:
sha256sum -c SHA256SUMS

# Kurulum (gerekli sistem bağımlılıklarını otomatik kurar):
sudo apt install ./safebox_2.2.0-1_amd64.deb
```

### 1. Sistem Bağımlılıkları ve Rust Araç Zinciri (MSRV: Rust 1.82+)

Ubuntu 24.04+ / Debian 13 (Trixie)+ üzerinde:

```bash
sudo apt update
sudo apt install build-essential bubblewrap xserver-xephyr x11-utils dbus-x11 dbus-daemon openbox pkexec python3 python3-gi python3-gi-cairo gir1.2-gtk-4.0 gir1.2-adw-1 librsvg2-common adwaita-icon-theme gsettings-desktop-schemas
```

*(İsteğe bağlı: Yalnızca Tam İzole RootFS modu için `sudo apt install debootstrap` kurun; `.deb` paketinde `debootstrap` `Suggests` olarak yer alır ve `safebox-setup` eksikse otomatik kurar.)*

> **Not (Rust 1.82+):** Debian 13 (`trixie`)+ üzerinde `cargo` ve `rustc` paketleri `1.82+` koşulunu karşılar. Ubuntu 22.04/24.04 üzerinde sistem `rustc` sürümü `1.75` olduğundan kaynaktan derleme için [rustup](https://rustup.rs/) kararlı (`stable`) araç zincirini kurun.

### 2. Kaynaktan Derleme ve Kurulum

```bash
git clone https://github.com/winexee/safebox.git
cd safebox
cargo build --release --offline --locked --workspace
sudo install -D -m 0755 target/release/safebox-core /usr/bin/safebox-core
sudo install -D -m 0755 target/release/safebox-setup /usr/bin/safebox-setup
sudo install -D -m 0755 usr/bin/safebox /usr/bin/safebox
sudo cp -r usr/share/safebox /usr/share/
```

### Arch Linux

Arch Linux paket tarifi: [`packaging/arch/PKGBUILD`](packaging/arch/PKGBUILD).

### 3. İsteğe Bağlı: Tam İzole RootFS Hazırlanması

Varsayılan Anında Ana Sistem modu RootFS indirmez. Tam İzole RootFS modu için GUI'deki **RootFS Kur** düğmesini kullanın veya:

```bash
sudo safebox-setup
```
*(Etkileşimsiz çalıştırma için `sudo safebox-setup --yes`. Bu işlem internet hızınıza bağlı olarak birkaç dakika sürebilir ve Cinnamon tabanlı minimal bir Ubuntu sistemini `/var/lib/safebox/rootfs` dizinine kurar.)*
`--distro` yalnızca `noble` (Ubuntu 24.04) ve `jammy` (Ubuntu 22.04) değerlerini kabul eder; diğer kod adları ve kontrol karakterleri kurulmadan reddedilir.

### RootFS Optimizasyonu ve Benchmark Altyapısı

- **Minimal doğrudan Cinnamon 2D paket listesi:** `cinnamon-core` yerine doğrudan Cinnamon bileşenleri (`cinnamon`, `cinnamon-session`, `cinnamon-control-center`, `cinnamon-settings-daemon`, `cinnamon-screensaver`, `muffin`, `cinnamon-l10n`, `dconf-gsettings-backend`, `librsvg2-common`) kurulur. Nemo, GNOME Terminal, GNOME System Monitor, Gedit, Epiphany, `Yaru`/`Adwaita`/`DMZ-White` temaları ve Türkçe (`tr_TR.UTF-8`, `C.UTF-8`) desteği eksiksiz korunurken Xephyr mimarisinde gerekmeyen `lightdm`, `xserver-xorg*`, `desktop-base` ve `plymouth` bağımlılıkları dışlanır.
- **Font ve yardımcı araç sadeleştirmesi:** `fonts-noto` yerine `fonts-liberation` + `fonts-dejavu-core`, XFCE'ye özgü `tumbler` çıkarılarak (Nemo dahili thumbnailer kullanır) gereksiz boyut azaltıldı.
- **`dpkg` `path-exclude` ve `apt` temizliği:** Kurulum öncesi `/etc/dpkg/dpkg.cfg.d/01-safebox-nodoc` yazılarak dokümantasyon/man/info/groff/lintian ve yabancı yereller (`tr*`, `en*`, `C*`, `locale.alias` ve `/usr/share/i18n` korunarak) dışlanır; Aşama 1 `debootstrap` `--components=main` ve `apt-get update -o Acquire::Languages=none` kullanır.
- **Ölçülen gerçek değerler ve simülasyonlar:**
  - *Gerçek Ubuntu 24.04.5 LTS VM karşılaştırması (`d01983e` vs güncel çalışma ağacı, `1280x800`, `6s`, `net=0`, `scripts/benchmark/compare_versions.py`)*: RootFS `1262.37 -> 1249.29 MiB` (`-13.08 MiB`, `678 -> 715` paket; yeni sürümde `706` `copyright` dosyası korundu, `d01983e`'de `0`), GUI boşta `141.07 -> 141.58 MiB` (`0.333% -> 0.000%` CPU), Cinnamon boşta `cg 317.05 -> 331.41 MiB` (`PSS 443.68 -> 457.34 MiB`, `0.81% -> 0.86%` CPU), sağlıklı oturum açılışı `165.2 -> 112.0 ms`.
  - *Gerçek Ubuntu 22.04 (`jammy`) RootFS kurulumu ve canlı Cinnamon 5.2 2D testi (Ubuntu 24.04 VM içinde)*: `1304.10 MiB` tahsis edilen (`1180.91 MiB` apparent, `691` paket, `682` `copyright` dosyası korundu, `dpkg --audit` temiz); Cinnamon 5.2.7, Nemo 5.2.4, GNOME Terminal 3.44.0, Gedit 41.0, GNOME System Monitor 42.0 ve Epiphany 42.4 canlı doğrulandı.
  - *APT metadata simülasyonları (canlı disk boyutu değildir)*: `noble` (`bench_disk.sh --simulate-noble`): `698 -> 662` paket (`-36`), `1217.36 -> 1150.12 MiB` `Installed-Size` (`-67.24 MiB`, `-21.78 MiB` indirme); `jammy` (`--simulate-jammy`): `681 -> 641` paket (`-40`), `1290.28 -> 1254.32 MiB` `Installed-Size` (`-35.97 MiB`, `-11.81 MiB` indirme).
  - *Açık bulgu:* Gerçek `debootstrap` kurulumunda (host `apt-get -s` simülasyonundan farklı olarak) `network-manager-gnome`'un `gnome-shell | policykit-1-gnome | polkit-1-auth-agent` bağımlılığı hem `noble` hem `jammy` üzerinde `gnome-shell` paketini çektiği için net disk kazancı sınırlı kaldı. 8 senaryoyu tekrarlamak için [`scripts/benchmark/README.md`](scripts/benchmark/README.md).

---

## 💻 Kullanım ve Test

Uygulamayı başlatmak için terminale yazın:

```bash
safebox
```

### Kontrol Merkezi Ayarları

| Ayar | Açıklama |
|---------|----------|
| **RAM Sınırı** | Cgroup v2 (`MemoryMax`) kullanılarak SafeBox süreçlerinin tüketebileceği maksimum RAM miktarı belirlenir. |
| **CPU Sınırı** | Cgroup v2 (`CPUQuota`) ve `taskset` ile işlemci kullanım kotası belirlenir. |
| **Seccomp BPF** | Varsayılan açıktır; yüksek riskli çekirdek, mount ve iç içe namespace sistem çağrılarını engeller. |
| **İnternet ve Ağ** | Varsayılan kapalıdır. Açıldığında host ağını kullanır; kapalıyken ağ namespace'i izole edilir. |
| **Ses** | Varsayılan kapalıdır. Açıldığında host PulseAudio/PipeWire soketine erişim verir. |
| **Paylaşım** | Varsayılan kapalıdır. Yalnızca RootFS modunda açıldığında `~/SafeBox-Paylasim` sandbox içerisine çift yönlü bağlanır (Host RO modunda zorla kapalıdır). |

### Sistem Testi (`test` / `test ultra` & Otomatik Testler)

GUI içindeki Konsol sekmesinden `developer` ardından `test` veya `test ultra` çalıştırıldığında RootFS bütünlüğü, `safebox-core status --json` durumu, Cgroup v2 (`MemoryMax`, `CPUQuota`), CPU affinity, namespace izolasyonu, `mountinfo`, `/dev`, UTS hostname, `NoNewPrivs=1` ve `Seccomp=2` canlı olarak doğrulanır.

Yerel geliştirme sırasında tüm Rust, ShellCheck ve Python testlerini çalıştırmak için:

```bash
cargo fmt --check
cargo clippy --workspace --all-targets -- -D warnings
SAFEBOX_REQUIRE_SECCOMP_BWRAP=1 cargo test --workspace --offline --locked
cargo build --release --offline --locked --workspace
shellcheck --severity=style usr/bin/safebox usr/share/safebox/guest-init usr/share/safebox/safebox-guest-blocker packaging/arch/update-checksum.sh
shellcheck -s bash -e SC2034,SC2154,SC2164 packaging/arch/PKGBUILD
python3 -m py_compile usr/share/safebox/safebox_gui.py usr/share/safebox/safebox_gui_state.py usr/share/safebox/safebox_diagnostics.py tests/test_safebox.py tests/test_sandbox_integration.py tests/check_version_consistency.py tests/gui_smoke.py
python3 tests/check_version_consistency.py --tag v2.2.0
env -u DISPLAY -u WAYLAND_DISPLAY python3 -m unittest discover -s tests -v
NO_AT_BRIDGE=1 GSK_RENDERER=cairo xvfb-run -a -s "-screen 0 1280x800x24" dbus-run-session -- python3 tests/gui_smoke.py
```

Ayrıntılı güvenlik modeli ve bildirimi için [`SECURITY.md`](SECURITY.md) dosyasına bakın.

---

## 🛡️ Güvenlik Mimarisi ve İzolasyon Sınırları (Tavizler)

- **Çekirdek (Kernel) Paylaşımı:** Sistem ayrı bir çekirdek (VM) kullanmaz. `uname -r` host bilgisini gösterir. Host çekirdeğindeki zafiyetlere karşı VM düzeyinde koruma sağlamaz.
- **Seccomp Filtrelemesi:** cBPF filtresi yüksek riskli çağrıları `-EPERM` ile engeller; `clone` çağrısında yalnızca namespace bayraklarını reddeder, böylece fork/thread çalışır. `clone3` için `ENOSYS` döndürerek libc'nin denetlenen `clone` yoluna geri dönmesini sağlar.
- **Grafik / X11 Sınırı:** GPU aygıt düğümleri (`/dev/dri`, `/dev/nvidia*`) ve host `:0` X11 soketi aktarılmaz; `-nolisten tcp` ile başlatılan izole Xephyr sunucusu içinde yazılım tabanlı rendering kullanılır.
- **Ses Soketleri:** Ses açıkken (`Audio=1`) PulseAudio veya PipeWire soketi doğrudan bağlanır; host mikrofona erişim/dinleme riski içerir.
- **Günlük ve Çalışma Zamanı Dosyaları:** Konuk oturumundaki değişiklikler RAM'de tutulup çıkışta silinir. Motor günlük dizini (`~/.local/share/safebox`, `0700`) ve `safebox-engine.log` (`0600`, `O_NOFOLLOW`), çalışma zamanı dizini (`$XDG_RUNTIME_DIR/safebox`, `0700`; üst `$XDG_RUNTIME_DIR` dizinine dokunmadan) ve çalışma zamanı kilit/PID/durum/BPF/kalp atışı dosyaları (`0600`) sıkı sahip ve sembolik bağlantı reddiyle korunur; `--import-file` dosyaları `0600` geçici aşamadan `0400` salt okunur duruma geçirilir.
- **İç İçe Sandbox (Nested):** `safebox-guest-blocker`, RootFS'te `bubblewrap` olmaması ve Seccomp BPF (`unshare`/`setns` engeli) ile iç içe sandbox oluşturma engellenmiştir.

---

## 📞 Destek ve Lisans

Bu proje **MIT Lisansı** altında yayınlanmıştır. Geliştirici: Mehmet Akif Şahin (winexee) — [GitHub Issues](https://github.com/winexee/safebox/issues)

### Snap Confinement Notu
SafeBox Snap paketi olarak dağıtıldığında `confinement: classic` kullanır. Strict AppArmor/seccomp katmanı `bwrap` namespace ve `/var/lib/safebox/rootfs` erişimini engellediği için `classic` zorunludur. Gerçek izolasyon Bubblewrap, Cgroup v2 ve Seccomp BPF mimarisi tarafından sağlanır.
