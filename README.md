# 🛡️ SafeBox — Geçici ve İzole Linux Masaüstü

[![License: MIT](https://img.shields.io/badge/License-MIT-yellow.svg)](https://opensource.org/licenses/MIT)
[![Ubuntu](https://img.shields.io/badge/Ubuntu-24.04%20LTS-orange.svg)](https://ubuntu.com/)
[![Release](https://img.shields.io/badge/Release-v2.2.0-brightgreen.svg)](https://github.com/winexee/safebox/releases)
[![Rust](https://img.shields.io/badge/Rust-1.82+-black.svg)](https://www.rust-lang.org/)
[![Python](https://img.shields.io/badge/Python-3.8+-blue.svg)](https://www.python.org/)
[![Bash](https://img.shields.io/badge/Bash-5.0+-red.svg)](https://www.gnu.org/software/bash/)
[![safebox](https://snapcraft.io/safebox/badge.svg)](https://snapcraft.io/safebox)

🌐 **[English documentation (README.en.md)](README.en.md)** · 🏗️ **[Mimari ve geliştirici rehberi](docs/ARCHITECTURE.md)** · 🛡️ **[Güvenlik politikası](SECURITY.md)**

SafeBox, Linux üzerinde ayrı bir masaüstü oturumu sunan, **Rust** ve **Bubblewrap** tabanlı bir namespace sanal alanıdır. Ana sistem dosyalarını korumaya yardımcı olur; bir sanal makine (VM) değildir ve ana makinenin Linux çekirdeğini paylaşır.

**v2.2.0:** Debian Bookworm `rootfs.squashfs` imajı, XFCE masaüstü, Firefox ESR ve `squashfuse`/`unsquashfs` çalışma zamanı desteği sunar; yayımlanan `.deb` paketinde RootFS için ayrıca indirme gerekmez. Host Read-Only modunda ana sistemde XFCE yoksa Openbox + `tint2` yedek oturumu kullanılabilir.

**Yayımlanmamış `main` değişiklikleri:** Multi-UID kullanıcı ad alanı (`newuidmap`/`newgidmap` + güvenli tek-UID yedeği), genişletilmiş Seccomp + `socket()` adres ailesi filtresi, isteğe bağlı AppArmor `userns` uyumluluk profili taslağı ve Debian security/updates destekli `build-rootfs.sh` iyileştirmeleri henüz yeni bir sürüm olarak yayımlanmamıştır.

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
- Seccomp klasik BPF (cBPF) filtresi varsayılan olarak etkindir ve `no_new_privs` uygulanır (`main` dalında yüksek riskli syscall engel listesi genişletilmiş ve `socket()` yalnızca `AF_UNIX`, `AF_INET`, `AF_INET6`, `AF_NETLINK` ile sınırlandırılmıştır). Cgroup v2 ayrıca CPU, RAM, takas ve görev sınırlarını uygular.
- Gömülü `rootfs.squashfs` salt okunur bağlanır. `/home/safebox`, `/tmp`, `/var` ve `/run` gibi oturum alanları geçici `tmpfs` olarak hazırlanır.
- Xephyr her oturumda `-tst` (XTEST kapalı) ve host adını içermeyen `0600` izinli `Xauthority` çerezi ile başlatılır; çerez konuk içine salt okunur bağlanır. Metin pano köprüsü açıldığında ANSI/OSC, NUL ve BiDi kontrol dizileri temizlenir.
- CLI ile doğrudan çalıştırma: `safebox-core --mode <host|rootfs> --desktop <xfce|openbox|icewm|auto> [--net] [--audio] [--share] [--import-file <yol>] [--experimental-writable] [--experimental-sudo]`. Çalışan oturumu görmek için `safebox-core status --json`, durdurmak için `safebox-core stop` kullanın. GUI Konsolu’nda `developer` komutuyla geliştirici araçlarını açtıktan sonra `test ultra` tanılama testlerini çalıştırır.

## 📋 Desteklenen sistemler

| Sistem | Durum |
|---|---|
| Ubuntu 24.04 LTS ve sonrası | GUI ve çalışma zamanı desteklenir; Rust MSRV `1.82` (`1.82.0` CI’de doğrulanır). `apparmor_restrict_unprivileged_userns=1` altında isteğe bağlı `debian/apparmor/safebox-core` taslağı kaynak depoda sunulur. |
| Debian 13 (Trixie) ve sonrası | GUI ve çalışma zamanı desteklenir. |
| Ubuntu 22.04 LTS | Core/CLI desteklenir; depodaki Libadwaita sürümü GUI’nin `>= 1.4` gereksinimini karşılamaz. |
| Arch Linux (`x86_64`) | `packaging/arch/PKGBUILD` ile paketleme desteklenir. |
| ARM64 (`aarch64`) | CI çapraz derlemesi mevcut; canlı ARM64 çalışma zamanı doğrulanmış değildir. |

## 🚀 Kurulum, paketleme ve çalıştırma

### Hazır `.deb` paketi (önerilen)

Ubuntu 24.04+ / Debian 13+ (`amd64`) için son sürüm paketini ve checksum dosyasını indirin:

- **İndir:** [Güncel `.deb` paketi](https://github.com/winexee/safebox/releases/latest/download/safebox_latest_amd64.deb) · [`SHA256SUMS`](https://github.com/winexee/safebox/releases/latest/download/SHA256SUMS) · [Tüm sürümler](https://github.com/winexee/safebox/releases/latest)

```bash
curl -fLO https://github.com/winexee/safebox/releases/latest/download/safebox_latest_amd64.deb
curl -fLO https://github.com/winexee/safebox/releases/latest/download/SHA256SUMS
sha256sum -c SHA256SUMS
sudo apt install ./safebox_latest_amd64.deb
```

Paket, gömülü RootFS’in FUSE ile bağlanması için `fuse3` bağımlılığını ve `squashfuse`/`squashfs-tools` seçeneklerini tanımlar; isteğe bağlı olarak `uidmap` (Multi-UID `--experimental-sudo`), `xsel | xclip` (metin pano köprüsü) ve `debootstrap` önerilir. Kurulumdan sonra uygulamayı `safebox` komutuyla başlatın; kaldırmak için `sudo apt remove safebox` çalıştırın.

### Kaynaktan derleme ve çalıştırma

Ubuntu 24.04+ / Debian 13+ üzerinde Rust `1.82+` ve çalışma zamanı bağımlılıklarını kurduktan sonra:

Ubuntu’nun depoladığı Rust sürümü `1.82`’den eskiyse derlemeden önce [rustup](https://rustup.rs/) ile güncel `stable` araç zincirini kurun.

```bash
sudo apt update
sudo apt install build-essential bubblewrap xserver-xephyr x11-utils x11-xserver-utils dbus-x11 dbus-daemon openbox tint2 pcmanfm xterm pkexec python3 python3-gi python3-gi-cairo gir1.2-gtk-4.0 gir1.2-adw-1 librsvg2-common adwaita-icon-theme gsettings-desktop-schemas fuse3 squashfuse squashfs-tools systemd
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

`main` dalında `scripts/build-rootfs.sh`, `${SUITE}-updates` ve `${SUITE}-security` depolarını `signed-by` ile etkinleştirip `apt-get upgrade` uygular; imaj içine `/etc/safebox-rootfs-build.info` ile `/etc/safebox-rootfs-manifest.txt` dosyalarını gömer (isteğe bağlı `--manifest-output <yol>` ile dışa da yazabilir).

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

## ⚠️ Bilinen sınırlar

- Varsayılan oturumda sanal alan içinde `sudo`, `apt install` ve `snap` ile paket kuramazsınız: RootFS salt okunurdur, çalışma alanları geçici `tmpfs`’tir ve `no_new_privs` yetki yükseltmeyi engeller. (İzole RootFS modunda isteğe bağlı `--experimental-writable` ve `--experimental-sudo` seçenekleri oturumluk yazılabilir OverlayFS ve sistemde `uidmap` + `/etc/subuid`–`/etc/subgid` varsa `--tmp-overlay /` ile Multi-UID / yoksa tek-UID sarmalayıcısı sağlar; ana makinede gerçek root yetkisi vermez ve host diskte subuid sahipli artık dosya bırakmaz.)
- `debian/apparmor/safebox-core` dosyası `flags=(unconfined)` ile yalnızca Ubuntu 24.04+ üzerinde isteğe bağlı bir `userns` uyumluluk taslağıdır; zorunlu AppArmor kısıtlaması (MAC confinement) sağlamaz ve kurulu olmadığında SafeBox güvenli biçimde tek-UID yedeğine döner.
- SafeBox ana makinenin Linux çekirdeğini paylaşır; tam donanım/çekirdek yalıtımı sağlamaz. Ağır sistem değişiklikleri, Windows `.exe`/Wine kurulumu veya zararlı yazılım analizi için QEMU/KVM tabanlı tam sanal makine kullanın.
- Ofis ve benzeri uygulamalar için kurulum gerektirmeyen taşınabilir `.AppImage` dosyalarını, paylaşım klasörü etkinse oradan `./uygulama.AppImage --appimage-extract-and-run` ile çalıştırabilirsiniz. Çıkarma geçici alanı RAM/tmpfs kullanabilir; bellek sınırını göz önünde bulundurun.
- Host Read-Only modunda ana sistem uygulamaları görünür, ancak salt okunurdur. Yazılabilir paylaşım yalnızca isteğe bağlı olarak izole RootFS modunda açılabilir.

## 🧪 Doğrulama

Sürüm ve README başlıklarını doğrulamak için:

```bash
python3 tests/check_version_consistency.py
```

Rust, ShellCheck ve Python kontrolleri için proje CI iş akışına veya [`docs/ARCHITECTURE.md`](docs/ARCHITECTURE.md) içindeki geliştirme komutlarına bakın. Güvenlik modeli ve güvenlik açığı bildirimi [`SECURITY.md`](SECURITY.md) dosyasındadır.

## 📞 Lisans ve destek

SafeBox MIT Lisansı ile yayımlanır. Hata bildirimleri ve özellik istekleri için [GitHub Issues](https://github.com/winexee/safebox/issues) sayfasını kullanın. Güvenlik açıklarını herkese açık issue yerine [GitHub Security Advisories](https://github.com/winexee/safebox/security/advisories/new) üzerinden bildirin.
