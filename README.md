# 🛡️ SafeBox — Geçici ve İzole Linux Masaüstü

[![License: MIT](https://img.shields.io/badge/License-MIT-yellow.svg)](https://opensource.org/licenses/MIT)
[![Ubuntu](https://img.shields.io/badge/Ubuntu-24.04%20LTS-orange.svg)](https://ubuntu.com/)
[![Release](https://img.shields.io/badge/Release-v2.6.0-brightgreen.svg)](https://github.com/winexee/safebox/releases)
[![Rust](https://img.shields.io/badge/Rust-1.82+-black.svg)](https://www.rust-lang.org/)
[![Python](https://img.shields.io/badge/Python-3.8+-blue.svg)](https://www.python.org/)
[![Bash](https://img.shields.io/badge/Bash-5.0+-red.svg)](https://www.gnu.org/software/bash/)
[![safebox](https://snapcraft.io/safebox/badge.svg)](https://snapcraft.io/safebox)

🌐 **[English documentation (README.en.md)](README.en.md)** · 🏗️ **[Mimari ve geliştirici rehberi](docs/ARCHITECTURE.md)** · 🛡️ **[Güvenlik politikası](SECURITY.md)**

SafeBox, Linux üzerinde ayrı bir masaüstü oturumu sunan, **Rust** ve **Bubblewrap** tabanlı, **çok katmanlı izolasyon (defense-in-depth)** sağlayan bir namespace sanal alanıdır. Ana sistem dosyalarını korumaya yardımcı olur; bir sanal makine (VM) değildir ve ana makinenin Linux çekirdeğini paylaşır.

**v2.6.0:** Eski `bwrap` sürümleri (Debian 12 / Pardus 23) için gerçek `fuse-overlayfs` OverlayFS yedek motoru, sadeleştirilmiş Türkçe/İngilizce ayar metinleri, `SafeBox` uygulama adı ve pencere simgesi düzeltmesi ile Debian 12 / Pardus 23 / Debian 13 / Ubuntu 24.04+ / Arch Linux için çoklu dağıtım paketleri sunar. Tüm çok katmanlı güvenlik özellikleri (Watchdog olay günlüğü, yapılandırılabilir `pids.max` / `MemorySwapMax=0`, `RLIMIT_CORE=0`, `--strict-seccomp`, `--identity-mask`, pano boyut seçici, `--quarantine-export`, `--landlock`, `--non-dumpable`) korunur. Gömülü XFCE `rootfs.squashfs` imajı yayımlanan paketlere dahildir; `Host Read-Only` yalnızca kullanıcı açıkça seçtiğinde çalışır.

> ⚠️ **İzolasyon sınırı:** SafeBox donanım sanallaştırması sağlamaz. Konuk uygulamalar ana makinenin çekirdeğini paylaşır. Ağ, ses ve yazılabilir paylaşım izinleri ayrıca açılabilir; özellikle şüpheli yazılımlar için aşağıdaki sınırlamaları okuyun.

## ✨ Özellikler

### Tek masaüstü: XFCE

- Gömülü RootFS’in varsayılan ve tek masaüstü ortamı **XFCE**’dir; Cinnamon 2D kaldırılmıştır.
- Eski yapılandırma veya `--desktop`/`SAFEBOX_DESKTOP` değerlerindeki `cinnamon` ve `cinnamon2d` adları geriye dönük uyumluluk için XFCE’ye yönlendirilir.
- Host Read-Only modunda ana sistemde XFCE kurulu değilse **Openbox + `tint2`** yedeği açılır. Arayüz, başlatma öncesinde ana sistem uygulamalarının (`/usr/share/applications`) salt okunur görüneceği konusunda uyarır.

### XFCE görünümü ve masaüstü uygulamaları

- Gömülü XFCE; `Arc-Dark` tema, `Papirus-Dark` ikonları, `DMZ-White` imleci ve `Noto Sans 10` yazı tipini kullanır. `xfwm4` kompozitörü kapalıdır (`use_compositing=false`).
- Alt panel `48px`, panel başlatıcı ikonları `28px`, sistem tepsisi ikonları `24px` boyutundadır. Whisker Menu eklentisi varsa `whiskermenu`, yoksa yerleşik `applicationsmenu` kullanılır.
- Arka plan görseli `safebox-wallpaper.png`’dir; görsel bulunmadığında masaüstü rengi `#1e222a` olur.
- Yanıltıcı “Ağ yönetimi etkin değil” tepsisi uyarısını önlemek için `nm-applet` otomatik başlatması gizlenir. Ana makinenin saat dilimi doğrulanmış `TZ` değeriyle aktarılır; geçerli değer yoksa konuk saat diliminden güvenli bir yedek alınır.
- XFCE masaüstü kısayolları için `gio` ile checksum tabanlı çalıştırma güveni ayarlanır.
- Gömülü RootFS’teki uygulama kısayolları: Firefox ESR (`firefox-esr`), Mousepad (`mousepad`), Thunar (`thunar`), XFCE Task Manager (`xfce4-taskmanager`) ve XFCE Terminal (`xfce4-terminal`).

### Güvenlik profilleri, ekran ve kaynaklar

- Üç oturum profili vardır: **Sıkı (Strict)** — izole RootFS, ağ/ses/paylaşım/yazılabilir katman kapalı; **Dengeli (Balanced)** — izole RootFS, ağ ve ses açık, paylaşım ve yazılabilir katman kapalı; **Geliştirici (Developer)** — izole RootFS, ağ, ses ve oturumluk yazılabilir OverlayFS açık, paylaşım kapalı. Üçünde de Seccomp açık, pano aktarımı ve deneysel `sudo` kapalıdır. (Host Read-Only ayrı bir sandbox modu olarak seçilebilir.)
- Profil göstergesi etkin mod ve izinlerle eşzamanlı güncellenir; el ile farklı izinler seçilirse özel durum gösterilir. Boş profil yer tutucusu yoktur. İzin tercihleri kalıcı ayarlara kaydedilmez.
- GUI çözünürlük seçenekleri: `800x600`, `1024x576`, `1024x768`, `1280x720`, `1366x768`, `1600x900`, `1920x1080`; varsayılan `1024x576`’dır. Seçim kullanılabilir çalışma alanını aşarsa arayüz boyutu uyarır ve uygun boyuta sığdırır. Xephyr yeniden boyutlandırılabilir (`-resizeable`).
- Arayüzdeki bellek ayarı disk kotası değil **RAM sınırıdır**: Cgroup v2 `MemoryMax` uygular ve takas kullanımını `MemorySwapMax=0` ile kapatır. `/home/safebox` oturumluk geçici `tmpfs` alanıdır; oturum kapanınca içeriği kalıcı olmaz.

### Güvenlik mimarisi ve tanılama

- Bubblewrap; kullanıcı, PID, UTS, IPC, Cgroup ve ağ namespace’lerini ayırır (`--unshare-all`; ağ izni açıldığında `--share-net` eklenir), tüm yetkileri koşulsuz düşürür (`--cap-drop ALL`) ve desteklendiğinde iç içe userns’i engeller (`--disable-userns --assert-userns-disabled`). Konuk hostname’i `safebox-sandbox`’tır.
- Seccomp klasik BPF (cBPF) filtresi varsayılan olarak etkindir ve `no_new_privs` uygulanır (genişletilmiş yüksek riskli syscall engel listesi + `socket()` için yalnızca `AF_UNIX`, `AF_INET`, `AF_INET6`, `AF_NETLINK` izin listesi). Cgroup v2 ayrıca CPU, RAM, takas ve görev sınırlarını uygular.
- Gömülü `rootfs.squashfs` salt okunur bağlanır. `/home/safebox`, `/tmp`, `/var` ve `/run` gibi oturum alanları geçici `tmpfs` olarak hazırlanır.
- Xephyr her oturumda `-tst` (XTEST kapalı) ve host adını içermeyen `0600` izinli `Xauthority` çerezi ile başlatılır; çerez konuk içine salt okunur bağlanır. Metin pano köprüsü açıldığında ANSI/OSC, NUL ve BiDi kontrol dizileri temizlenir.
- CLI ile doğrudan çalıştırma: `safebox-core --mode <host|rootfs> --desktop <xfce|openbox|icewm|auto> [--pids-max <N>] [--allow-swap] [--strict-seccomp] [--identity-mask] [--quarantine-export] [--landlock] [--non-dumpable] [--import-file <yol>] [--experimental-writable] [--experimental-sudo]`. Çalışan oturumu görmek için `safebox-core status --json`, durdurmak için `safebox-core stop` kullanın. GUI Konsolu’nda `developer` komutuyla geliştirici araçlarını açtıktan sonra `test ultra` tanılama testlerini çalıştırır.

### İsteğe bağlı (Opt-in) Katmanlı Güvenlik Özellikleri

| Özellik | CLI / GUI Anahtarı | Açıklama |
|---|---|---|
| **Watchdog Olay Günlüğü** | Arayüzde otomatik | `pids.events`, `memory.events` ve pano kırpma/temizleme olaylarını Watchdog günlüğüne yazar. |
| **Cgroup v2 DoS Sınırları** | `--pids-max <N>`, `--disable-swap` / `--allow-swap` | Varsayılan `TasksMax=1536` ve `MemorySwapMax=0`; GUI Kaynaklar sayfasından `512` (Sıkı) / `1536` (Varsayılan) / `2048` (Geliştirici) seçilebilir. |
| **Ek Sıkı Seccomp** | `--strict-seccomp` (`chk_strict_seccomp`) | Ağ kapalıyken `localhost` (`127.0.0.1`/`::1`) dahil `AF_INET`/`AF_INET6` soketlerini de `EPERM` ile engeller; `sudo`/Geliştirici çağrılarını bozmaz. |
| **Kimlik / İz Maskeleme** | `--identity-mask` (`chk_identity_mask`) | Her oturumda rastgele `safebox-xxxxxxxx` hostname, `TZ=UTC` ve `C.UTF-8` yerel ayarı uygular. |
| **Pano Boyut Sınırı Seçici** | `clipboard_size_combo` (`64 KiB` / `256 KiB` / `1 MiB`) | Düz metin pano köprüsünde boyut sınırı seçimi; aşım ve ANSI/BiDi temizleme olayları Watchdog’a bildirilir. |
| **Kontrollü Çıkış / Karantina Klasörü** | `--quarantine-export` (`chk_quarantine_export`) | `/home/safebox/Karantina-Cikis` altındaki dosyaları kapanışta FD-tabanlı `openat` + `O_NOFOLLOW` ve kotalarla `0600` (çalıştırma bitsiz) olarak `~/SafeBox-Karantina/<UTC-id>/` altına aktarır; symlink, hardlink ve özel dosyaları reddeder. |
| **Landlock LSM Ek Kilidi** | `--landlock` (`chk_landlock`) | Guest `python3` + `ctypes` (`guest_landlock.py`) ile çekirdek Landlock ABI v1–v4 kuralları uygular; desteklenmeyen çekirdeklerde veya `experimental_sudo` altında zarif geri düşüş yapar. |
| **Exec Öncesi Döküm Kilidi** | `--non-dumpable` (`chk_non_dumpable`) | Exec öncesi guest sarmalayıcı katmanında `PR_SET_DUMPABLE=0` uygular (`exec` sonrası core dump koruması `RLIMIT_CORE=0` ile devam eder). |

## 📋 Desteklenen sistemler

| Sistem | Durum |
|---|---|
| Ubuntu 22.04 LTS / 24.04 LTS ve türevleri (Mint, Pop!_OS, Zorin) | GUI (`Libadwaita >= 1.2`) ve çalışma zamanı desteklenir; yayımlanan `.deb` ikilileri `ubuntu-22.04` (`glibc 2.35`) tabanında derlenir. `apparmor_restrict_unprivileged_userns=1` altında isteğe bağlı `debian/apparmor/safebox-core` taslağı sunulur. |
| Debian 12 (Bookworm) / Debian 13 (Trixie) / Pardus 23 / LMDE | GUI (`Libadwaita >= 1.2`) ve çalışma zamanı desteklenir (`glibc 2.36+`). |
| Arch Linux ve türevleri (`x86_64` — EndeavourOS, Manjaro, CachyOS) | `packaging/arch/PKGBUILD` ile paketleme ve çalışma zamanı desteklenir. |
| ARM64 (`aarch64`) | CI çapraz derlemesi mevcut; canlı ARM64 çalışma zamanı doğrulanmış değildir. |

## 🚀 Kurulum, paketleme ve çalıştırma

### Hazır Dağıtım Paketleri (önerilen)

Her dağıtım için uygun paketi [GitHub Releases (Latest)](https://github.com/winexee/safebox/releases/latest) sayfasından indirin ve `SHA256SUMS.txt` ile doğrulayın:

| Dağıtım | İndirilecek Paket | Kurulum Komutu |
|---|---|---|
| **Debian 12 (Bookworm) / LMDE 6** | `safebox_2.6.0-1_debian12_amd64.deb` | `sudo apt install ./safebox_2.6.0-1_debian12_amd64.deb` |
| **Pardus 23** | `safebox_2.6.0-1_pardus23_amd64.deb` | `sudo apt install ./safebox_2.6.0-1_pardus23_amd64.deb` |
| **Debian 13 (Trixie)** | `safebox_2.6.0-1_debian13_amd64.deb` | `sudo apt install ./safebox_2.6.0-1_debian13_amd64.deb` |
| **Ubuntu 24.04+ / Mint 22+ / Pop!_OS** | `safebox_2.6.0-1_ubuntu24.04_amd64.deb` | `sudo apt install ./safebox_2.6.0-1_ubuntu24.04_amd64.deb` |
| **Genel Debian/Ubuntu uyumlu (en geniş `glibc`)** | `safebox_latest_amd64.deb` | `sudo apt install ./safebox_latest_amd64.deb` |
| **Arch Linux / EndeavourOS / Manjaro / CachyOS** | `safebox-2.6.0-1-x86_64.pkg.tar.zst` | `sudo pacman -U ./safebox-2.6.0-1-x86_64.pkg.tar.zst` |

```bash
curl -fLO https://github.com/winexee/safebox/releases/latest/download/safebox_latest_amd64.deb
curl -fLO https://github.com/winexee/safebox/releases/latest/download/SHA256SUMS.txt
sha256sum -c --ignore-missing SHA256SUMS.txt
sudo apt install ./safebox_latest_amd64.deb
```

Paket, gömülü RootFS’in FUSE ile bağlanması için `fuse3` bağımlılığını ve `squashfuse`/`squashfs-tools` seçeneklerini tanımlar; isteğe bağlı olarak `uidmap` (Multi-UID `--experimental-sudo`), `xsel | xclip` (metin pano köprüsü) ve `debootstrap` önerilir. Kurulumdan sonra uygulamayı `safebox` komutuyla başlatın; kaldırmak için `sudo apt remove safebox` çalıştırın.

### Kaynaktan derleme ve çalıştırma

Ubuntu 24.04+ / Debian 13+ üzerinde Rust `1.82+` ve çalışma zamanı bağımlılıklarını kurduktan sonra:

Ubuntu’nun depoladığı Rust sürümü `1.82`’den eskiyse derlemeden önce [rustup](https://rustup.rs/) ile güncel `stable` araç zincirini kurun.

```bash
sudo apt update
sudo apt install build-essential bubblewrap xserver-xephyr x11-utils x11-xserver-utils dbus-x11 dbus-daemon openbox tint2 pcmanfm xterm pkexec python3 python3-gi python3-gi-cairo gir1.2-gtk-4.0 gir1.2-adw-1 librsvg2-common adwaita-icon-theme gsettings-desktop-schemas fuse3 fuse-overlayfs squashfuse squashfs-tools systemd
```

İsteğe bağlı olarak Multi-UID deneysel `sudo` için `uidmap`, metin pano köprüsü için `xsel` veya `xclip` kurabilirsiniz.

```bash
git clone https://github.com/winexee/safebox.git
cd safebox
cargo build --release --offline --locked --workspace
sudo install -D -m 0755 target/release/safebox-core /usr/bin/safebox-core
sudo install -D -m 0755 target/release/safebox-setup /usr/bin/safebox-setup
sudo install -D -m 0755 usr/bin/safebox /usr/bin/safebox
sudo install -d /usr/share/safebox
sudo cp -a usr/share/safebox/. /usr/share/safebox/
sudo install -D -m 0644 usr/share/applications/safebox.desktop /usr/share/applications/safebox.desktop
safebox
```

Kaynak ağacında gömülü Debian RootFS imajı yoksa uygulama Host Read-Only modunu kullanabilir. İmajı ayrıca oluşturmak için `mmdebstrap` veya `debootstrap` ve `squashfs-tools` kurup:

```bash
sudo ./scripts/build-rootfs.sh --comp zstd --output usr/share/safebox/rootfs.squashfs
```

`scripts/build-rootfs.sh`, `${SUITE}-updates` ve `${SUITE}-security` depolarını `signed-by` ile etkinleştirip `apt-get upgrade` uygular; imaj içine `/etc/safebox-rootfs-build.info` ile `/etc/safebox-rootfs-manifest.txt` dosyalarını gömer (isteğe bağlı `--manifest-output <yol>` ile dışa da yazabilir).

İsteğe bağlı Ubuntu RootFS’i kurmak için `sudo safebox-setup` komutunu kullanın; etkileşimsiz kurulum `sudo safebox-setup --yes` ile yapılabilir.

### Arch Linux

Depoda bulunan `packaging/arch/PKGBUILD` tarifini kullanın:

```bash
cd packaging/arch
makepkg -si
```

Tarif `x86_64` içindir. `debootstrap`, `xsel` ve SquashFS bağlama/açma araçları isteğe bağlı bağımlılıklardır.

### Snap

Depodaki `snap/snapcraft.yaml`, `core24` tabanlı ve `classic` confinement kullanan Snap paketini tanımlar. Snapcraft kurulu sistemde depo kökünde paketi oluşturup Store’dan kurabilirsiniz:

```bash
snapcraft
sudo snap install safebox --classic
```

`classic` confinement, Bubblewrap namespace’leri, Cgroup ve RootFS kurulumunun çalışabilmesi için gereklidir.

## 🛡️ Tehdit Modeli ve Bilinen Sınırlılıklar

SafeBox, **çok katmanlı izolasyon (derinlemesine savunma / defense-in-depth)** yaklaşımıyla günlük keşif, şüpheli dosya inceleme ve geçici çalışma alanları için riski azaltır; ancak bir sanal makine (VM) değildir:

- **Ortak Linux çekirdeği:** Konuk süreçler ana makinenin Linux çekirdeğini paylaşır. Çekirdek sıfır-gün açıklarına karşı donanım sanallaştırması (QEMU/KVM) yerine geçmez.
- **Kasıtlı iletişim kanalları:** Ağ paylaşımı (`--share-net`) ana makine ağına ve soyut Unix soketlerine erişim açar; metin pano köprüsü (özellikle Sanal Alan → Ana Sistem yönü) metin sızıntısı riskini artırır; Xephyr X11 katmanı paylaşımlı ekran penceresi sunar (`-tst` ve oturumluk `Xauthority` ile sertleştirilmiştir); donanım GPU hızlandırması izolasyon gereği kapalı tutulur.
- **`PR_SET_DUMPABLE=0` ve `execve()` sınırı:** Linux çekirdeği okunabilir/non-setuid bir ikilinin `execve()` çağrısında `dumpable` bayrağını `1` (`SUID_DUMP_USER`) değerine geri sıfırlar. Bu nedenle `exec` sonrası core dump koruması `RLIMIT_CORE=0` (soft+hard), `ptrace` koruması ise PID ad alanı + Seccomp filtresi ile sağlanır; `--non-dumpable` yalnızca `exec` öncesi sarmalayıcı katmanı için ek sertleştirmedir.
- **Landlock ABI çekirdek farkı:** Dosya sistemi kuralları Linux `5.13+` (ABI v1–v3), TCP port engeli Linux `6.7+` (ABI v4+, yalnızca ağ kapalı + `--strict-seccomp` açıkken) gerektirir. Eski çekirdeklerde veya `--experimental-sudo` altında zarif geri düşüş yapılır.
- **Varsayılan salt-okunur oturum:** Varsayılan oturumda sanal alan içinde `sudo`, `apt install` ve `snap` ile paket kuramazsınız: RootFS salt okunurdur, çalışma alanları geçici `tmpfs`’tir ve `no_new_privs` yetki yükseltmeyi engeller. (**Tam İzole RootFS** modunda isteğe bağlı `--experimental-writable` ve `--experimental-sudo` seçenekleri oturumluk yazılabilir OverlayFS ve sistemde `uidmap` + `/etc/subuid`–`/etc/subgid` varsa `--tmp-overlay /` ile Multi-UID / yoksa tek-UID sarmalayıcısı sağlar; ana makinede gerçek root yetkisi vermez.)
- `debian/apparmor/safebox-core` dosyası `flags=(unconfined)` ile yalnızca Ubuntu 24.04+ üzerinde isteğe bağlı bir `userns` uyumluluk taslağıdır; zorunlu AppArmor MAC confinement sağlamaz.
- Host Read-Only modunda ana sistem uygulamaları salt okunur görünür; yazılabilir paylaşım yalnızca isteğe bağlı olarak Tam İzole RootFS modunda açılabilir.
- Non-systemd dağıtımlarda (`systemd-run` yoksa) Cgroup v2 kaynak sınırları uygulanamadığı için SafeBox fail-closed (çıkış kodu `107`) davranır.

## 🧪 Doğrulama

Sürüm ve README başlıklarını doğrulamak için:

```bash
python3 tests/check_version_consistency.py
```

Rust, ShellCheck ve Python kontrolleri için proje CI iş akışına veya [`docs/ARCHITECTURE.md`](docs/ARCHITECTURE.md) içindeki geliştirme komutlarına bakın. Güvenlik modeli ve güvenlik açığı bildirimi [`SECURITY.md`](SECURITY.md) dosyasındadır.

## 📞 Lisans ve destek

SafeBox MIT Lisansı ile yayımlanır. Hata bildirimleri ve özellik istekleri için [GitHub Issues](https://github.com/winexee/safebox/issues) sayfasını kullanın. Güvenlik açıklarını herkese açık issue yerine [GitHub Security Advisories](https://github.com/winexee/safebox/security/advisories/new) üzerinden bildirin.
