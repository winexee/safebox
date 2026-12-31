# SafeBox — Geçici ve Yalıtılmış Linux Masaüstü

[![License: MIT](https://img.shields.io/badge/License-MIT-yellow.svg)](https://opensource.org/licenses/MIT)
[![Ubuntu](https://img.shields.io/badge/Ubuntu-24.04%20LTS-orange.svg)](https://ubuntu.com/)
[![Release](https://img.shields.io/badge/Release-v2.8.5-brightgreen.svg)](https://github.com/winexee/safebox/releases)
[![Rust](https://img.shields.io/badge/Rust-1.82+-black.svg)](https://www.rust-lang.org/)
[![Python](https://img.shields.io/badge/Python-3.8+-blue.svg)](https://www.python.org/)
[![Bash](https://img.shields.io/badge/Bash-5.0+-red.svg)](https://www.gnu.org/software/bash/)
[![safebox](https://snapcraft.io/safebox/badge.svg)](https://snapcraft.io/safebox)

**[English documentation (README.en.md)](README.en.md)** · **[Mimari ve geliştirici rehberi](docs/ARCHITECTURE.md)** · **[Tedarik zinciri güvenliği](docs/SUPPLY_CHAIN.md)** · **[Güvenlik politikası](SECURITY.md)**

SafeBox, Linux üzerinde ayrı ve geçici bir masaüstü oturumu sunan, **Rust** ve **Bubblewrap** tabanlı bir **katmanlı uygulama ve dosya sistemi yalıtımı** (defense-in-depth) aracıdır. Kişisel dosyalarınızı ve ana sistem dizinlerini korumaya yardımcı olur; ancak bir hipervizör veya donanım tabanlı sanal makine (VM) değildir ve ana makinenin Linux çekirdeğini paylaşır.

**v2.8.5:** Pardus 25 (`debian:trixie` uyumluluk hedefi) için özel `.deb` yayın paketi (`safebox_2.8.5-1_pardus25_amd64.deb`) ekleyen ve `--experimental-sudo` (`dpkg`/`apt install` `PATH`, yazılabilir geçici `/etc` hesapları, `0700` `fuse-overlayfs` maskeleri), `rootfs clean-cache` kilit/FUSE denetimi, SafeBox ikon doğrulaması ile `Özel` (`Custom`) profil dil geçişi tutarlılığını birleştiren bakım sürümüdür (GTK 4.8.3 / Libadwaita 1.2.2 uyumlu). Yayımlanan paketler gömülü XFCE `rootfs.squashfs` imajını içerir; `Host Read-Only` yalnızca kullanıcı açıkça seçtiğinde çalışır.

> **Yalıtım sınırı:** SafeBox katmanlı uygulama ve dosya sistemi yalıtımı sağlar; donanım sanallaştırması değildir. Konuk uygulamalar ana makinenin Linux çekirdeğini paylaşır. Gerçek zararlı yazılım analizi veya çekirdek düzeyinde ayrım gerektiren işler için QEMU/KVM gibi bir sanal makine kullanın.

## Özellikler

### Modern 6 Sayfalık Arayüz (GTK 4.8.3 / Libadwaita 1.2.2)

- **6 düzenli bölüm:** `Genel Bakış`, `Kaynak ve Ekran`, `İzinler ve Paylaşım`, `Konsol ve Tanılama`, `Ayarlar` ve `Hakkında`.
- **Pardus 23 / Debian 12 uyumluluğu:** Arayüz stilleri (`usr/share/safebox/style.css`) `load_from_data` ile yüklenir; GTK 4.10+ veya Libadwaita 1.4+ gerektiren bileşenler kullanılmaz. Açık ve koyu tema desteği sunar.
- **Salt-okunur Genel Bakış:** Ana sayfada yalnızca oturum durumu, tek dinamik `Başlat`/`Durdur` düğmesi, `Tanılama` kısayolu ve aktif yapılandırmayı gösteren 4 salt-okunur özet satırı (`Aktif Profil`, `Kaynak Tahsisi`, `Ekran Yapılandırması`, `Yalıtım ve Maskeleme`) yer alır.
- **Dinamik sistem tespiti, imzalı güncelleme ve tedarik zinciri güvenliği:** `Hakkında` sayfasındaki `Hedef Sistem` satırı çalışan işletim sistemini `/etc/os-release` dosyasından otomatik okur. Sol kenar çubuğunun altındaki sürüm etiketi yalnızca Python standart kütüphanesiyle periyodik güncelleme kontrolü yapar ve durum bilgisini renkli gösterir (`Güncel` yeşil, `Güncel değil` kırmızı, `Çevrimdışı` ve `Kontrol edilemedi` nötr). `Hakkında` sayfasındaki `Sürüm ve Güncelleme` bölümü paket bütünlüğü/imza durumunu, manuel `Güncellemeleri Kontrol Et` düğmesini ve `Adw.MessageDialog` onaylı, resmi GitHub Releases URL ön eki, `SHA256SUMS.txt` (`hmac.compare_digest`) ve yapılandırıldığında fail-closed `minisign` (Ed25519) imza doğrulaması yapan güncelleyiciyi sunar; sürümlerde CycloneDX 1.5 SBOM (`safebox-sbom.cdx.json`) ve build provenance üretilir ([`docs/SUPPLY_CHAIN.md`](docs/SUPPLY_CHAIN.md)).
- **RootFS Yönetim Merkezi ve Wayland mimari hazırlığı:** `Ayarlar` sayfasındaki `RootFS Yönetim Merkezi` sürüm, disk/önbellek kullanımı, temel bileşen/paket özeti, bütünlük doğrulaması, onaylı önbellek temizliği ve `.prev` yedeğinden geri alma sunar; etkin oturum varken bakım işlemleri kilitlenir. Çekirdekteki modüler `DisplayBackend` katmanı varsayılan `Xephyr` (`x11`) akışını korurken gelecekteki Wayland desteği için `--display-backend` yapılandırma iskeletini hazırlar.
- **İsteğe bağlı oturum güvenlik raporu:** Varsayılan olarak kapalı gelir; `Ayarlar` üzerinden etkinleştirildiğinde dosya içeriği veya kişisel yollar içermeden profil, mekanizmalar, açık izinler, CPU/RAM özeti, süre, dosya sayıları, watchdog uyarıları ve kontrol sonuçlarını `Konsol ve Tanılama` bölümünden `0600` izinli JSON veya hafif PDF olarak dışa aktarır.
- **Gelişmiş arka plan Tanılama taraması:** `Tanılama` düğmesi arayüzü dondurmadan arka planda `safebox-core` sürüm/bayrak uyumunu (`--ram-mb`), kritik sistem araçlarını (`bwrap`, `Xephyr`, `systemd-run`, `dbus-daemon`, `fuse-overlayfs`), `/dev/fuse` ve userns izinlerini, RootFS ve `settings.json` bütünlüğünü ve son motor günlüğü hatalarını tarayıp `[BİLGİ]`, `[OK]`, `[UYARI]`, `[HATA]` etiketleriyle çözüm önerileri sunar.

### Masaüstü Ortamı: XFCE

- Gömülü RootFS'in varsayılan masaüstü ortamı **XFCE**'dir (`Arc-Dark` tema, `Papirus-Dark` simgeler, `DMZ-White` imleç, `Noto Sans 10`, `xfwm4` kompozitörü kapalı).
- Gömülü RootFS uygulama kısayolları: Firefox ESR (`firefox-esr`), Mousepad (`mousepad`), Thunar (`thunar`), XFCE Task Manager (`xfce4-taskmanager`) ve XFCE Terminal (`xfce4-terminal`).
- Host Read-Only modunda ana sistemde XFCE kurulu değilse hafif **Openbox + `tint2`** yedeği açılır ve ana sistem uygulamaları (`/usr/share/applications`) salt-okunur görünür.

### Kaynak ve Ekran Sınırları

- **İşlemci ve Bellek:** Çekirdek sayısı ve MB cinsinden RAM sınırı (`Cgroup v2` `MemoryMax`) adım kutularıyla ayarlanır; yüksek RAM seçimlerinde `/proc/meminfo` `MemAvailable` değerini de dikkate alan uyarı gösterilir. Bellek sınırı disk kotası değildir; `/home/safebox` ve `/tmp` oturumluk bellek içi `tmpfs` (`%50 MemTotal` çekirdek varsayılanı) olarak bağlandığından misafir içinde görünen kapasite ana makine toplam RAM'inin yarısı kadardır, yazılan dosyalar `MemoryMax` RAM havuzunu uygulamalarla paylaşır ve oturum kapanınca sıfırlanır.
- **Süreç (PIDs) ve Swap:** Eşzamanlı süreç sınırı (`512`, `1536`, `2048`) ve disk takasını kapatma (`MemorySwapMax=0`) `Kaynak ve Ekran` sayfasından yönetilir.
- **Sanal Ekran:** `800x600` ile `1920x1080` arası çözünürlükler (varsayılan `1024x576`) veya `Tam Ekran Başlat` seçeneği sunulur. Xephyr yeniden boyutlandırılabilir (`-resizeable`), `-tst` (XTEST kapalı) ve `0600` izinli oturumluk `Xauthority` çereziyle çalışır; pencere başlığı `SAFEBOX_LANG` değerine göre TR/EN (`SafeBox Güvenli Çalışma Alanı` / `SafeBox Secure Workspace`) yerelleştirilir ve dock kimliği `-name SafeBoxWorkspace` (`WM_CLASS`) + `safebox-workspace.desktop` ile eşleştirilir.

## Güvenlik Profilleri (`Sıkı`, `Dengeli`, `Esnek`)

SafeBox başlatılırken güvenlik profili seçimi gerekir. Profiller, **Ayrı RootFS (XFCE)** üzerinde hazır bir başlangıç yapılandırması uygular; izin tercihleri hiçbir zaman diske kaydedilmez ve her oturumda sıfırdan başlar.

- **Sıkı (`Strict`):** İnternet, ses, paylaşım ve yazılabilir sistem katmanı kapalı en kısıtlı oturumdur; şüpheli dosya veya belgeleri ağsız ortamda incelemek için uygundur.
- **Dengeli (`Balanced`):** Günlük güvenli web gezintisi ve medya kullanımı için ağ ve ses erişimini açar, dosya paylaşımı ve yazılabilir sistem katmanını kapalı tutar.
- **Esnek (`Flexible`):** Oturum içinde geçici yazılım/paket denemeleri yapabilmek için ağ ve sese ek olarak oturumluk yazılabilir sistem katmanını (OverlayFS) açar; oturum kapanınca tüm sistem değişiklikleri silinir.

| Özellik / İzin | Sıkı | Dengeli | Esnek |
|---|---|---|---|
| **Sanal Alan Modu** | Ayrı RootFS (XFCE) | Ayrı RootFS (XFCE) | Ayrı RootFS (XFCE) |
| **Seccomp Filtresi** | Açık | Açık | Açık |
| **Ağ Erişimi** | Kapalı | Açık | Açık |
| **Ses Erişimi** | Kapalı | Açık | Açık |
| **Geçici Yazılabilir Katman (OverlayFS)** | Kapalı | Kapalı | Açık |
| **Yazılabilir Paylaşılan Klasör** | Kapalı | Kapalı | Kapalı |
| **Deneysel `sudo`** | Kapalı | Kapalı | Kapalı |
| **Pano Paylaşımı** | Kapalı | Kapalı | Kapalı |
| **Sıkı Seccomp / Kimlik Maskeleme / Landlock / Karantina / Non-dumpable** | Kapalı (isteğe bağlı) | Kapalı (isteğe bağlı) | Kapalı (isteğe bağlı) |
| **PIDs Sınırı / Swap Kapatma** | `1536` / Açık | `1536` / Açık | `1536` / Açık |

**Özel (`Custom`) profil durumu:** Herhangi bir profil seçildikten sonra `İzinler ve Paylaşım` veya `Kaynak ve Ekran` içindeki oturum izinlerinden (ağ, ses, Seccomp, Sıkı Seccomp, kimlik maskeleme, Landlock, karantina, OverlayFS, paylaşılan klasör, deneysel `sudo`, pano modu/boyutu, PIDs sınırı veya swap ayarı) herhangi birini el ile değiştirirseniz aktif profil göstergesi otomatik olarak **Özel** durumuna geçer. Bir profil düğmesine tekrar tıklayarak şablon varsayılanlarına dönebilirsiniz.

## İzinler ve Paylaşım Seçenekleri

Aşağıdaki liste `İzinler ve Paylaşım` sayfasındaki tüm gerçek seçenekleri ve günlük kullanımdaki etkilerini açıklar:

### Ağ erişimi (`chk_net`)
- **Ne yapar?** Sanal alan içindeki uygulamaların internete ve yerel ağa çıkıp çıkamayacağını belirler.
- **Açık olduğunda:** Tarayıcı ve diğer uygulamalar ana bilgisayarın ağ bağlantısını kullanarak internete erişebilir.
- **Kapalı olduğunda / Güvenlik notu:** Ağ ad alanı tamamen ayrılır ve dışarıya hiçbir bağlantı kurulamaz. Açık olması ana sistem ağını ve soyut Unix soketlerini paylaştığı için yalnızca gerektiğinde açılmalıdır.

### Yerel ağ bağlantılarını da tamamen kes — Sıkı Seccomp (`chk_strict_seccomp`)
- **Ne yapar?** Ağ erişimi kapalıyken içerideki uygulamaların kendi içinde yerel (`localhost` / `127.0.0.1` / `::1`) ağ soketi açmasını da engeller.
- **Açık olduğunda:** `AF_INET` ve `AF_INET6` soket çağrıları Seccomp düzeyinde reddedilir; destekleyen çekirdeklerde Landlock ile TCP bağlantıları da kısıtlanır.
- **Kapalı olduğunda / Güvenlik notu:** Günlük kullanımda kapalı kalabilir. `Ağ erişimi` açıkken veya `Seccomp` kapalıyken bu seçenek otomatik olarak devre dışı bırakılır.

### Ses erişimi (`chk_audio`)
- **Ne yapar?** Sanal alan içindeki uygulamaların hoparlör ve mikrofon gibi ses aygıtlarına erişimini kontrol eder.
- **Açık olduğunda:** Video, toplantı veya medya uygulamalarında ana sistemin ses sunucusu (PipeWire/PulseAudio) üzerinden ses alınır.
- **Kapalı olduğunda / Güvenlik notu:** Sanal alan tamamen sessiz çalışır. Açık olması ana sistem ses soketini paylaştığı için mikrofon erişimini de açabilir.

### Seccomp sistem çağrısı filtresi (`chk_seccomp`)
- **Ne yapar?** İçerideki uygulamaların Linux çekirdeğine yapabileceği yüksek riskli sistem çağrılarını filtreler.
- **Açık olduğunda:** Varsayılan olarak etkindir; gereksiz veya tehlikeli çekirdek çağrılarını ve izin verilmeyen soket ailelerini engeller.
- **Kapalı olduğunda / Güvenlik notu:** Çekirdek saldırı yüzeyi belirgin şekilde genişler ve arayüzde `Koruma azaltıldı` uyarısı görünür. Yalnızca özel sorun giderme durumları dışında kapatılmamalıdır.

### Bilgisayar adını ve saat dilimini gizle — Kimlik ve UTC maskeleme (`chk_identity_mask`)
- **Ne yapar?** Oturum içindeki bilgisayar adını, saat dilimini ve sistem dilini ana sistemden ayırarak standartlaştırır.
- **Açık olduğunda:** Her açılışta rastgele bir bilgisayar adı (`safebox-xxxxxxxx`) atanır, saat dilimi `UTC` ve yerel ayar `C.UTF-8` yapılır.
- **Kapalı olduğunda / Güvenlik notu:** Sabit `safebox-sandbox` adı ve ana sistem saat dilimi kullanılır. Gizlilik odaklı gezinti için açılması önerilir.

### Ek dosya erişim kilidi — Landlock LSM (`chk_landlock`)
- **Ne yapar?** Çekirdeğin Landlock güvenlik modülüyle içerideki programların dokunabileceği klasörleri ek bir katmanla sınırlar.
- **Açık olduğunda:** Uygulamalar yalnızca izin verilen çalışma dizinlerine erişebilir (Linux `5.13+` gerekir).
- **Kapalı olduğunda / Güvenlik notu:** Yalnızca standart Bubblewrap bağlama sınırları uygulanır. Çekirdek desteklemiyorsa veya `Deneysel sudo` açıksa otomatik olarak devre dışı bırakılır.

### Başlangıç aşaması bellek koruması — Non-dumpable (`chk_non_dumpable`)
- **Ne yapar?** Oturumun başlangıç sarmalayıcı adımında belleğin hata dökümü (core dump) ve `ptrace` ile okunmasını kısıtlar (`PR_SET_DUMPABLE=0`).
- **Açık olduğunda:** Başlangıç hazırlık aşaması ek bellek korumasıyla çalışır.
- **Kapalı olduğunda / Güvenlik notu:** Çalışma sırasındaki temel core dump koruması (`RLIMIT_CORE=0`) ve PID ad alanı yalıtımı zaten otomatik olarak etkindir.

### Güvenli dosya çıkarma klasörü — Karantina (`chk_quarantine_export`)
- **Ne yapar?** Sanal alan içinden ana bilgisayara kontrollü biçimde dosya almak için tek yönlü bir çıkış klasörü oluşturur.
- **Açık olduğunda:** İçeride `/home/safebox/Karantina-Cikis` klasörüne koyduğunuz normal dosyalar, oturum kapandığında çalıştırma izni kaldırılarak (`0600`) `~/SafeBox-Karantina/<UTC-id>/` altına taşınır; sembolik bağlantılar (symlink), hardlink'ler ve özel dosyalar reddedilir.
- **Kapalı olduğunda / Güvenlik notu:** Sanal alan kapandığında içerideki tüm geçici dosyalar silinir. `Yazılabilir paylaşılan klasör` de aynı anda açıksa, doğrudan paylaşım klasörü karantina sınırını aşabileceği için arayüz uyarı gösterir.

### Geçici yazılabilir sistem katmanı — OverlayFS (`chk_experimental_writable`)
- **Ne yapar?** Normalde salt-okunur olan sistem klasörlerine (`/usr`, `/etc`, `/var`) oturum süresince geçici yazma izni verir.
- **Açık olduğunda:** Sistem dosyalarını değiştiren uygulamaları veya kurulumları deneyebilirsiniz; oturum kapandığında tüm değişiklikler silinir (`Esnek` profilinde açıktır).
- **Kapalı olduğunda / Güvenlik notu:** Sistem dizinleri tamamen salt-okunur kalır. Yalnızca `Ayrı RootFS` modunda kullanılabilir; ana makinenin gerçek sistem dosyalarına hiçbir zaman dokunulmaz.

### Yazılabilir paylaşılan klasör (`chk_share`)
- **Ne yapar?** Ana bilgisayardaki `~/SafeBox-Paylasim` klasörünü sanal alana okuma/yazma izniyle bağlar.
- **Açık olduğunda:** Sanal alan ile ana bilgisayar arasında doğrudan iki yönlü dosya alışverişi yapılabilir.
- **Kapalı olduğunda / Güvenlik notu:** Ana bilgisayar ev diziniyle hiçbir yazılabilir klasör paylaşılmaz. Açık olması sanal alanın ana makinedeki bu klasöre kalıcı dosya yazabilmesine izin verir; yalnızca `Ayrı RootFS` modunda açılabilir.

### `sudo` / Yükseltilmiş yetki — Deneysel (`chk_experimental_sudo`)
- **Ne yapar?** `Ayrı RootFS` oturumunu konteyner içinde `root` (`uid=0`) ve `sudo` desteğiyle başlatır.
- **Açık olduğunda:** `OverlayFS` ile birlikte kullanıldığında oturum içinde `apt` veya sistem düzenlemeleri yapılabilir. Sistemde `uidmap` (`newuidmap`/`newgidmap` ve `/etc/subuid`–`/etc/subgid`) varsa gerçek Multi-UID ad alanı, yoksa tek-UID sarmalayıcısı kullanılır.
- **Kapalı olduğunda / Güvenlik notu:** Oturum standart yetkisiz kullanıcıyla ve `no_new_privs` kilidiyle çalışır. Açık olması ana makinede gerçek `root` yetkisi **vermez**, ancak konteyner içi yetki yüzeyini genişlettiği ve Landlock'u devre dışı bıraktığı için yalnızca gerektiğinde kullanılmalıdır.

### Pano paylaşımı ve pano boyut sınırı (`clipboard_combo`, `clipboard_size_combo`)
- **Ne yapar?** Ana bilgisayar ile sanal alan arasında yalnızca düz metin kopyala/yapıştır köprüsünü ve tek seferde aktarılabilecek azami metin boyutunu (`64 KiB`, `256 KiB` varsayılan, `1 MiB`) belirler.
- **Açık olduğunda:** Seçilen yöne göre (`Bilgisayardan Sanal Alana`, `Sanal Alandan Bilgisayara` veya `Çift Taraflı`) düz metin aktarılır; zararlı ANSI/OSC, NUL ve BiDi kontrol karakterleri otomatik temizlenir (ana sistemde `xclip` veya `xsel` gerekir).
- **Kapalı olduğunda / Güvenlik notu:** Varsayılan olarak `Kapalı` gelir ve panolar tamamen ayrı kalır. `Sanal Alandan Bilgisayara` ve `Çift Taraflı` modları parola/token sızıntısı riski taşıdığı için arayüzde yüksek etki uyarısı gösterir.

### Çoklu dosya aktarım kuyruğu ve sürükle-bırak (`btn_import_file`, `Gtk.DropTarget`)
- **Ne yapar?** Ana bilgisayardan seçtiğiniz, sürükleyip bıraktığınız veya dosya yöneticisinde `SafeBox ile Aç` (`safebox --import %F`) ile gönderdiğiniz birden fazla normal dosyayı (en fazla `64` dosya, dosya başına en fazla `256 MiB`) arka plan kuyruğunda sırayla sanal alana salt-okunur (`0400`) hazırlar.
- **Açık olduğunda / Kullanıldığında:** Her dosya için tür, boyut, SHA-256 özeti, durum etiketi ve ilerleme çubuğu gösterilir; dosyalar sanal alan içinde `~/Imported` dizininde salt-okunur görünür ve orijinal dosyalar değiştirilmez.
- **Kapalı olduğunda / Güvenlik notu:** Dizinler, sembolik bağlantılar (symlink), hardlink'ler, özel dosyalar ve `256 MiB` üstü dosyalar reddedilir; iptal veya hata durumunda yarım kalan `.tmp` kopyalar güvenli biçimde silinir.

## Desteklenen Sistemler

| Sistem | Durum |
|---|---|
| Debian 12 (Bookworm) / Pardus 23 / LMDE 6 | GUI (`GTK 4.8.3+`, `Libadwaita >= 1.2`) ve çalışma zamanı desteklenir (`glibc 2.36+`). |
| Debian 13 (Trixie) / Pardus 25 | GUI (`Libadwaita >= 1.2`) ve çalışma zamanı desteklenir. |
| Ubuntu 22.04 LTS / 24.04 LTS ve türevleri (Mint, Pop!_OS, Zorin) | GUI (`Libadwaita >= 1.2`) ve çalışma zamanı desteklenir; `apparmor_restrict_unprivileged_userns=1` altında isteğe bağlı `debian/apparmor/safebox-core` taslağı sunulur. |
| Arch Linux ve türevleri (`x86_64` — EndeavourOS, Manjaro, CachyOS) | `packaging/arch/PKGBUILD` ve yayımlanan `.pkg.tar.zst` paketi ile desteklenir. |
| ARM64 (`aarch64`) | CI çapraz derlemesi mevcuttur; canlı ARM64 çalışma zamanı doğrulanmış değildir. |

## Kurulum, Paketleme ve Çalıştırma

### Hazır Dağıtım Paketleri (Önerilen)

Her dağıtım için uygun `v2.8.5` paketini [GitHub Releases (Latest)](https://github.com/winexee/safebox/releases/latest) sayfasından indirin ve `SHA256SUMS.txt` ile doğrulayın:

| Dağıtım | İndirilecek Paket | Kurulum Komutu |
|---|---|---|
| **Debian 12 (Bookworm) / LMDE 6** | `safebox_2.8.5-1_debian12_amd64.deb` | `sudo apt install ./safebox_2.8.5-1_debian12_amd64.deb` |
| **Pardus 23** | `safebox_2.8.5-1_pardus23_amd64.deb` | `sudo apt install ./safebox_2.8.5-1_pardus23_amd64.deb` |
| **Debian 13 (Trixie)** | `safebox_2.8.5-1_debian13_amd64.deb` | `sudo apt install ./safebox_2.8.5-1_debian13_amd64.deb` |
| **Pardus 25** | `safebox_2.8.5-1_pardus25_amd64.deb` | `sudo apt install ./safebox_2.8.5-1_pardus25_amd64.deb` |
| **Ubuntu 24.04+ / Mint 22+ / Pop!_OS** | `safebox_2.8.5-1_ubuntu24.04_amd64.deb` | `sudo apt install ./safebox_2.8.5-1_ubuntu24.04_amd64.deb` |
| **Genel Debian/Ubuntu uyumlu (`glibc 2.36+`)** | `safebox_latest_amd64.deb` | `sudo apt install ./safebox_latest_amd64.deb` |
| **Arch Linux / EndeavourOS / Manjaro / CachyOS** | `safebox-2.8.5-1-x86_64.pkg.tar.zst` | `sudo pacman -U ./safebox-2.8.5-1-x86_64.pkg.tar.zst` |

> **Pardus 25 uyumluluk notu:** `safebox_2.8.5-1_pardus25_amd64.deb` paketi CI üzerinde `debian:trixie` kapsayıcısında Debian 13 / Pardus 25 `glibc` (`<= 2.41`) ve paket bağımlılığı uyumluluğu hedeflenerek derlenip temiz kurulum testinden geçirilir; fiziksel bir Pardus 25 kurulumu üzerinde ayrıca çalışma zamanı testi yapılmamıştır.

```bash
curl -fLO https://github.com/winexee/safebox/releases/latest/download/safebox_latest_amd64.deb
curl -fLO https://github.com/winexee/safebox/releases/latest/download/SHA256SUMS.txt
sha256sum -c --ignore-missing SHA256SUMS.txt
sudo apt install ./safebox_latest_amd64.deb
```

Paket, gömülü RootFS'in FUSE ile bağlanması için `fuse3` ve `fuse-overlayfs` bağımlılıklarını ile `squashfuse`/`squashfs-tools` seçeneklerini tanımlar; isteğe bağlı olarak `uidmap` (Multi-UID `--experimental-sudo`), `xsel | xclip` (metin pano köprüsü) ve `debootstrap` önerilir. Kurulumdan sonra `safebox` komutuyla başlatın; kaldırmak için `sudo apt remove safebox` çalıştırın.

### Kaynaktan Derleme ve Çalıştırma

Rust `1.82+` ve çalışma zamanı bağımlılıklarını kurduktan sonra (dağıtım deposundaki Rust `1.82`'den eskiyse [rustup](https://rustup.rs/) kullanın):

```bash
sudo apt update
sudo apt install build-essential bubblewrap xserver-xephyr x11-utils x11-xserver-utils dbus-x11 dbus-daemon openbox tint2 pcmanfm xterm pkexec python3 python3-gi python3-gi-cairo gir1.2-gtk-4.0 gir1.2-adw-1 librsvg2-common adwaita-icon-theme gsettings-desktop-schemas fuse3 fuse-overlayfs squashfuse squashfs-tools systemd
```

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
sudo install -D -m 0644 usr/share/applications/safebox-open.desktop /usr/share/applications/safebox-open.desktop
sudo install -D -m 0644 usr/share/applications/safebox-workspace.desktop /usr/share/applications/safebox-workspace.desktop
safebox
```

Gömülü RootFS imajını kendiniz üretmek için `mmdebstrap` (veya `debootstrap`) ve `squashfs-tools` kurup:

```bash
sudo ./scripts/build-rootfs.sh --comp zstd --output usr/share/safebox/rootfs.squashfs
```

### Arch Linux

Depodaki `packaging/arch/PKGBUILD` tarifiyle yerelde paketleyebilirsiniz (`x86_64`):

```bash
cd packaging/arch
makepkg -si
```

### Snap

Depodaki `snap/snapcraft.yaml`, `core24` tabanlı ve `classic` confinement kullanan Snap paketini tanımlar (Bubblewrap namespace'leri ve Cgroup için gereklidir). Yerelde derlenen `.snap` paketini kurmak için:

```bash
snapcraft
sudo snap install --dangerous --classic ./safebox_*.snap
```

Snap Store üzerinden kurmak için (not: Snap Store kanalı GitHub Releases sürümünden geride olabilir):

```bash
sudo snap install safebox --classic
```

## Tehdit Modeli ve Bilinen Sınırlılıklar

SafeBox, **katmanlı uygulama ve dosya sistemi yalıtımı** ile günlük gezinti, şüpheli dosya inceleme ve geçici çalışma alanları için riski azaltır; ancak bir hipervizör/VM değildir:

- **Ortak Linux çekirdeği:** Konuk süreçler ana makinenin Linux çekirdeğini paylaşır. Çekirdek sıfır-gün açıklarına karşı donanım sanallaştırması (QEMU/KVM) yerine geçmez.
- **Kasıtlı iletişim kanalları:** Ağ paylaşımı (`--share-net`) ana makine ağına ve soyut Unix soketlerine erişim açar; ses paylaşımı mikrofon erişimini açabilir; pano paylaşımı (özellikle Sanal Alan → Ana Sistem yönü) metin sızıntısı riskini artırır; donanım GPU aktarımı yalıtım gereği kapalı tutulur.
- **Non-dumpable ve `execve()` sınırı:** Linux çekirdeği non-setuid ikililerin `execve()` çağrısında `dumpable` bayrağını sıfırladığından `exec` sonrası core dump koruması `RLIMIT_CORE=0`, `ptrace` koruması ise PID ad alanı ve Seccomp ile sağlanır.
- **Landlock çekirdek gereksinimi:** Dosya sistemi kuralları Linux `5.13+`, TCP port engeli Linux `6.7+` gerektirir; desteklenmeyen sistemlerde veya `--experimental-sudo` altında zarif geri düşüş yapılır.
- **Non-systemd ortamlar:** `systemd-run` bulunmayan dağıtımlarda Cgroup v2 kaynak sınırları uygulanamadığı için SafeBox fail-closed (çıkış kodu `107`) davranır.
- **CLI ile kullanım:** Doğrudan `safebox-core --mode <host|rootfs> --desktop <xfce|openbox|icewm|auto> [--display-backend <x11|wayland>] [--ram-mb <MB>] [--fullscreen] [--pids-max <N>] [--allow-swap] [--strict-seccomp] [--identity-mask] [--quarantine-export] [--landlock] [--non-dumpable] [--import-file <yol>]... [--experimental-writable] [--experimental-sudo]` ile çalıştırılabilir; durum için `safebox-core status --json`, RootFS yönetimi için `safebox-core rootfs <info|verify|clean-cache|rollback> --json`, durdurmak için `safebox-core stop` kullanılır.

## Doğrulama ve Testler

`v2.8.5` sürümü toplam **134 Rust testi** (`90` `safebox-core` + `15` `cli_integration` + `29` `safebox-setup`), **82 Python birim testi**, GTK4/Libadwaita arayüz smoke testi ve sürüm tutarlılık denetimi ile doğrulanır:

```bash
python3 tests/check_version_consistency.py
cargo test
python3 tests/test_safebox.py
GTK_A11Y=none python3 tests/gui_smoke.py
```

Ayrıntılı mimari ve geliştirici komutları için [`docs/ARCHITECTURE.md`](docs/ARCHITECTURE.md), güvenlik politikası için [`SECURITY.md`](SECURITY.md) dosyasına bakın.

## Lisans ve Destek

SafeBox MIT Lisansı ile yayımlanır. Hata bildirimleri ve özellik istekleri için [GitHub Issues](https://github.com/winexee/safebox/issues) sayfasını kullanın. Güvenlik açıklarını herkese açık issue yerine [GitHub Security Advisories](https://github.com/winexee/safebox/security/advisories/new) üzerinden bildirin.
