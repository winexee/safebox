# 🛡️ SafeBox - Geçici Konteyner Masaüstü (Varsayılan: Salt Okunur Ana Sistem)

[![License: MIT](https://img.shields.io/badge/License-MIT-yellow.svg)](https://opensource.org/licenses/MIT)
[![Ubuntu](https://img.shields.io/badge/Ubuntu-24.04%20LTS-orange.svg)](https://ubuntu.com/)
[![Release](https://img.shields.io/badge/Release-v2.1.1-brightgreen.svg)](https://github.com/winexee/safebox/releases)
[![Rust](https://img.shields.io/badge/Rust-1.82+-black.svg)](https://www.rust-lang.org/)
[![Python](https://img.shields.io/badge/Python-3.8+-blue.svg)](https://www.python.org/)
[![Bash](https://img.shields.io/badge/Bash-5.0+-red.svg)](https://www.gnu.org/software/bash/)
[![safebox](https://snapcraft.io/safebox/badge.svg)](https://snapcraft.io/safebox)

🌐 **[English Documentation (README.en.md)](README.en.md)** | 🏗️ **[Mimari ve Geliştirici Rehberi (docs/ARCHITECTURE.md)](docs/ARCHITECTURE.md)** | 🛡️ **[Güvenlik Politikası (SECURITY.md)](SECURITY.md)**

SafeBox, Linux üzerinde şüpheli dosyaları incelemek, güvenli ortamda gezinmek ve ana sistem dosya yapısını korumak için geliştirilmiş, **Rust** çekirdekli ve **Bubblewrap** tabanlı bir **konteyner (namespace)** sanal alanıdır.

**v2.1.1:** Sertleştirilmiş Acil Durdurma / watchdog / `--import-file` / Seccomp denetimi, modüler Rust çekirdeği, açık cgroup v2 telemetry hata bildirimleri ve `SECURITY.md`.

> ⚠️ **UYARI - İzolasyon Sınırları:** SafeBox bir "Sanal Makine (VM)" DEĞİLDİR. Tam donanım izolasyonu sağlamaz ve çekirdeği ana sistemle paylaşır. GPU düğümleri (`/dev/dri`, NVIDIA) ve ana sistem X11 ekranı aktarılmaz. Salt Okunur Ana Sistem modu seçili sistem yollarını salt okunur bağlar; ev dizini, `/tmp`, `/var` ve `/run` Xephyr (`-nolisten tcp`) içinde geçicidir.

---

## ✨ Temel Özellikler & Çok Dilli Mimari

### 🔒 Güvenlik & Yerel İkililer (Rust)
* **Rust Çekirdek Motoru (`crates/safebox-core`):** Sıfır harici crate bağımlılığı ile derlenen yerel ikili; `config`, `mounts`, `seccomp`, `import_file`, `lifecycle`, `telemetry` modülleriyle `flock` kilit yönetimi, sinyal tuzakları, `Xephyr` yaşam döngüsü, `--exec-bwrap` FD 7/8 köprüsü, `bwrap` yürütmesi ve `status --json` durum sözleşmesini yönetir.
* **Rust RootFS Kurulumu (`crates/safebox-setup`):** RAII (`Drop`) geri alma korumalı kurulum ikilisi; hata veya kesintide bind-mount edilen `/proc`, `/dev`, `/sys` noktalarını güvenle ayırır, kritik sistem yollarının silinmesini engeller ve `.old` yedeğini geri yükler.
* **Sanal Alan Modları ve Masaüstleri:** Varsayılan Anında Ana Sistem modu RootFS indirmeden başlar; Tam İzole RootFS gelişmiş seçenek olarak kalır. Masaüstü seçimi Otomatik (Openbox, IceWM, XFCE, Cinnamon) veya belirli bir oturum olabilir.
* **Namespace İzolasyonu:** Bubblewrap ile User, PID, UTS, IPC, Cgroup (`--unshare-cgroup-try`) ve isteğe bağlı Network namespace'leri ayrılır.
* **Seccomp BPF Koruması:** Doğrudan Rust çekirdeği tarafından üretilen klasik BPF filtresi (`seccomp.rs`) varsayılan olarak aktiftir; `unshare`, `setns`, `mount`, `bpf`, `userfaultfd`, `io_uring_*`, `kexec_load`, `keyctl` ve `ptrace` gibi tehlikeli çekirdek çağrılarını `-EPERM` ile engeller.
* **Sınırlandırılmış Kaynaklar:** Cgroup v2 (`systemd-run --user --scope`) ile maksimum CPU ve RAM kullanım limiti fail-closed olarak uygulanır.
* **Acil Durdurma Anahtarı (Emergency Kill Switch):** `safebox-core stop` ile /proc kimlik ve `starttime` doğrulaması yaparak çalışan sanal alanı hemen durdurur.
* **Yanıt Vermeyen Sanal Alan Watchdog'u:** Motor ve Xephyr masaüstü yanıtını ayrı izler, 2 adımlı histerezis ile takılmalarda kurtarma seçeneği sunar (veri kaybını önlemek için sessiz otomatik kapatma yapmaz).
* **Tek Tıklamalı Güvenlik Profilleri:** Strict, Balanced ve Dev profilleriyle oturum bazlı güvenlik ayarlarını hızlıca seçin; Genel Bakış'ta etkin profili görün.
* **Canlı Kaynak İzleme:** Cgroup v2 `memory.current` ve `cpu.stat` üzerinden CPU/bellek kullanımını izleyin; telemetry kullanılamıyorsa açık hata bildirilir.
* **Dosya İçe Aktarma (`--import-file`):** En fazla `256 MiB` boyutlu tek bir dosyayı özel, salt okunur bağlama (`/home/safebox/Imported/<dosya>`) ile SafeBox oturumuna aktarın.

### 🖥️ Kullanıcı Deneyimi (Python/GTK4 + Libadwaita + Bash)
* **SafeBox Masaüstü (`safebox_gui.py`, `safebox_gui_state.py`, `safebox_diagnostics.py`):** GTK4 ve Libadwaita ile oluşturulmuş, Koyu/Açık/Sistem tema destekli Türkçe/İngilizce arayüzde RAM/CPU sınırlarını, Seccomp, ağ, ses ve paylaşım izinlerini yönetin; `safebox-core status --json` üzerinden engellemesiz (non-blocking) canlı durumu izleyin.
* **Masaüstü Oturumu (`guest-init`):** Hafif Bash başlatıcısı `dbus` içinde seçilen masaüstünü veya otomatik olarak en hafif kurulu oturumu açar.

### 📦 Standart İçerik (RootFS)
* **Epiphany:** Web tarayıcısı
* **Nemo:** Dosya yöneticisi
* **GNOME Terminal:** Komut satırı
* **Gedit:** Metin düzenleyici
* **GNOME System Monitor:** Kaynak takibi

---

## 🚀 Derleme ve Kurulum

### 1. Sistem Bağımlılıkları ve Rust Araç Zinciri

```bash
sudo apt update
sudo apt install build-essential cargo rustc bubblewrap xserver-xephyr dbus-x11 python3 python3-gi gir1.2-gtk-4.0 gir1.2-adw-1 librsvg2-common debootstrap pkexec openbox x11-utils
```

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

Arch Linux packaging recipe: [`packaging/arch/PKGBUILD`](packaging/arch/PKGBUILD).

### 3. İsteğe Bağlı: Tam İzole RootFS Hazırlanması

Varsayılan Anında Ana Sistem modu RootFS indirmez. Tam İzole RootFS modu için GUI'deki **RootFS Kur** düğmesini kullanın veya:

SafeBox'ın çalışabilmesi için izole dosya sisteminin oluşturulması gerekir:

```bash
sudo safebox-setup
```
*(Etkileşimsiz çalıştırma için `sudo safebox-setup --yes`. Bu işlem internet hızınıza bağlı olarak birkaç dakika sürebilir ve Cinnamon tabanlı minimal bir Ubuntu sistemini `/var/lib/safebox/rootfs` dizinine kurar.)*
`--distro` yalnızca `noble` (Ubuntu 24.04) ve `jammy` (Ubuntu 22.04) değerlerini kabul eder; diğer kod adları ve kontrol karakterleri kurulmadan reddedilir.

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
| **Paylaşım** | Varsayılan kapalıdır. Açıldığında `~/SafeBox-Paylasim` sandbox içerisine çift yönlü bağlanır. |

### Sistem Testi (`test` / `test ultra` & Otomatik Testler)

GUI içindeki Konsol sekmesinden `developer` ardından `test` veya `test ultra` çalıştırıldığında RootFS bütünlüğü, `safebox-core status --json` durumu, Cgroup v2 (`MemoryMax`, `CPUQuota`), CPU affinity, namespace izolasyonu, `mountinfo`, `/dev`, UTS hostname, `NoNewPrivs=1` ve `Seccomp=2` canlı olarak doğrulanır.

Yerel geliştirme sırasında tüm Rust, ShellCheck ve Python testlerini çalıştırmak için:

```bash
cargo fmt --check
cargo clippy --workspace --all-targets -- -D warnings
SAFEBOX_REQUIRE_SECCOMP_BWRAP=1 cargo test --workspace
cargo build --release --offline --locked --workspace
shellcheck --severity=style usr/bin/safebox usr/share/safebox/guest-init usr/share/safebox/safebox-guest-blocker packaging/arch/update-checksum.sh
python3 tests/check_version_consistency.py
env -u DISPLAY -u WAYLAND_DISPLAY python3 -m unittest discover -s tests -v
NO_AT_BRIDGE=1 GSK_RENDERER=cairo xvfb-run -a -s "-screen 0 1280x800x24" dbus-run-session -- python3 tests/gui_smoke.py
```

Ayrıntılı güvenlik modeli ve bildirimi için [`SECURITY.md`](SECURITY.md) dosyasına bakın.

---

## 🛡️ Güvenlik Mimarisi ve İzolasyon Sınırları (Tavizler)

- **Çekirdek (Kernel) Paylaşımı:** Sistem ayrı bir çekirdek (VM) kullanmaz. `uname -r` host bilgisini gösterir. Host çekirdeğindeki zafiyetlere karşı VM düzeyinde koruma sağlamaz.
- **Seccomp Filtrelemesi:** cBPF filtresi yüksek riskli çağrıları `-EPERM` ile engeller; `clone` çağrısında yalnızca namespace bayraklarını reddeder, böylece fork/thread çalışır. `clone3` için `ENOSYS` döndürerek libc'nin denetlenen `clone` yoluna geri dönmesini sağlar.
- **Grafik / X11 Sınırı:** GPU aygıt düğümleri (`/dev/dri`, NVIDIA) ve host `:0` X11 soketi aktarılmaz; `-nolisten tcp` ile başlatılan izole Xephyr sunucusu içinde yazılım tabanlı rendering kullanılır.
- **Ses Soketleri:** Ses açıkken (`Audio=1`) PulseAudio veya PipeWire soketi doğrudan bağlanır; host mikrofona erişim/dinleme riski içerir.
- **Loglama:** Dosya değişiklikleri RAM'de tutulup çıkışta silinir; ancak motor günlükleri `~/.local/share/safebox/safebox-engine.log` altında kalır.
- **İç İçe Sandbox (Nested):** `safebox-guest-blocker`, RootFS'te `bubblewrap` olmaması ve Seccomp BPF (`unshare`/`setns` engeli) ile iç içe sandbox oluşturma engellenmiştir.

---

## 📞 Destek ve Lisans

Bu proje **MIT Lisansı** altında yayınlanmıştır. Geliştirici: Mehmet Akif Şahin (winexee) — [GitHub Issues](https://github.com/winexee/safebox/issues)

### Snap Confinement Notu
SafeBox Snap paketi olarak dağıtıldığında `confinement: classic` kullanır. Strict AppArmor/seccomp katmanı `bwrap` namespace ve `/var/lib/safebox/rootfs` erişimini engellediği için `classic` zorunludur. Gerçek izolasyon Bubblewrap, Cgroup v2 ve Seccomp BPF mimarisi tarafından sağlanır.
