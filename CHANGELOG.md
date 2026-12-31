# SafeBox v2.8.5 (2026-12-31)

## Türkçe

- **Pardus 25 (Debian 13 / Trixie) `.deb` Yayın Paketi:** `.github/workflows/release.yml` derleme matrisine `debian:trixie` kapsayıcısı üzerinde çalışan ayrı `pardus25` hedefi (`safebox_<sürüm>-1_pardus25_amd64.deb`) eklendi; paket `SHA256SUMS.txt`, tedarik zinciri provenance tasdiki, GitHub `Latest` sürüm yüklemesi ve uygulama içi güncelleyici dağıtım eşleştiricisine dahil edildi (derleme Debian 13 / Pardus 25 `glibc <= 2.41` ve bağımlılık uyumluluğunu hedefler; fiziksel Pardus 25 kurulumu üzerinde ayrıca çalışma zamanı testi yapılmamıştır).
- **Sudo, Önbellek, İkon, GUI ve Paketleme Sertleştirmeleri (`1df7ae4`, `ae9cc1e`, `b127056`):** `--experimental-sudo` modunda `dpkg`/`apt install` için `PATH` içine `/usr/local/sbin:/usr/sbin:/sbin` eklenmesi, yazılabilir geçici `/etc/{passwd,group,shadow}` ve `root` `/bin/bash` kabuğu, `fuse-overlayfs` `0700` dizin maskeleri, `rootfs clean-cache` `flock`/FUSE kontrolleri, SafeBox ikon symlink/imza doğrulaması, `Özel` (`Custom`) profilin `TR <-> EN` dil geçişlerinde korunması ve `uidmap` / `fuse-overlayfs` / XFCE `skel` paketleme iyileştirmeleri bu sürümde birleştirildi.

## English

- **Pardus 25 (Debian 13 / Trixie) `.deb` Release Target:** Added a dedicated `pardus25` matrix target (`safebox_<version>-1_pardus25_amd64.deb`) built inside `debian:trixie` in `.github/workflows/release.yml`, wired into `SHA256SUMS.txt`, provenance attestation, GitHub `Latest` release publishing, and the in-app updater distro matcher (targets Debian 13 / Pardus 25 `glibc <= 2.41` and package dependency compatibility; not separately runtime-tested on a bare-metal Pardus 25 installation).
- **Sudo, Cache, Icon, GUI & Packaging Hardening (`1df7ae4`, `ae9cc1e`, `b127056`):** Includes `/usr/local/sbin:/usr/sbin:/sbin` in guest-root `PATH` for `dpkg`/`apt install`, writable ephemeral `/etc/{passwd,group,shadow}` with `/bin/bash` for `root`, `0700` directory masks for `fuse-overlayfs`, `flock`/FUSE guards in `rootfs clean-cache`, SafeBox icon symlink/signature validation, `Custom` (`Özel`) profile persistence across `TR <-> EN` language switches, and `uidmap` / `fuse-overlayfs` / XFCE `skel` packaging alignments.

# SafeBox v2.8.4 (2026-12-31)

## Türkçe

- **Sudo / Yazılabilir RootFS ve Önbellek Sertleştirmeleri:** `--experimental-sudo` ortamında `dpkg`/`apt install` (`ldconfig`, `start-stop-daemon`) uyumluluğu için `PATH` içine `/usr/local/sbin:/usr/sbin:/sbin` eklendi; tek-UID dahil yazılabilir modlarda `/etc/{passwd,group,shadow}` geçici overlay üzerinde yazılabilir bırakılıp `root` kabuğu `/bin/bash` yapıldı; `fuse-overlayfs` yedek yolunda okunamayan `0700` dizinler `--tmpfs` ile maskelendi; SafeBox ikon çözümleyicisine symlink ve imza/boyut doğrulaması, `rootfs clean-cache` akışına ise başlatma `flock` ve aktif FUSE bağlaması kontrolü eklendi.
- **`Özel` (`Custom`) Profil Tutarlılığı:** Doğrudan `Özel` seçildiğinde `TR <-> EN` dil geçişlerinde profil seçimi ve ipucu metni korunur, üst profil rozeti risk durumuna göre (`status-pill` / `warning-pill`) güncellenir.
- **Paketleme ve RootFS `skel` Hizalaması:** `debian/control` içinde `uidmap` `Recommends` seviyesine alındı, `snapcraft.yaml` içine `fuse3` ve `fuse-overlayfs` eklendi, `scripts/build-rootfs.sh` ve XFCE `skel` panel şablonları SafeBox ikonuyla eşitlendi.

## English

- **Sudo / Writable RootFS & Cache Hardening:** Added `/usr/local/sbin:/usr/sbin:/sbin` to `PATH` in `--experimental-sudo` for `dpkg`/`apt install` (`ldconfig`, `start-stop-daemon`), kept `/etc/{passwd,group,shadow}` writable on ephemeral overlays with `/bin/bash` for `root`, masked host-unreadable `0700` directories under `fuse-overlayfs`, hardened SafeBox icon resolution against symlinks and corrupt/empty files, and added `flock` + active FUSE mount checks to `rootfs clean-cache`.
- **Custom Profile Persistence & Badge Styling:** Preserved manual `Custom` (`Özel`) security profile selection across `TR <-> EN` language switches and synced the header badge risk class (`status-pill` / `warning-pill`).
- **Packaging & RootFS `skel` Alignment:** Promoted `uidmap` to `Recommends` in `debian/control`, staged `fuse3` and `fuse-overlayfs` in `snapcraft.yaml`, and embedded `safebox.svg` with aligned XFCE `skel` panel templates in `scripts/build-rootfs.sh`.

# SafeBox v2.8.3 (2026-12-31)

## Türkçe

- **Güvenlik Profili `Özel` (`Custom`) Butonu:** İzinler ve Paylaşım sayfasındaki `Sıkı | Dengeli | Esnek` buton grubuna 4. buton olarak `Özel` (`Custom`) eklendi; izin anahtarları değiştirildiğinde otomatik olarak `Özel` aktif olur ve ipucu metni gösterilir, doğrudan tıklandığında mevcut anahtar durumları korunur.

## English

- **Custom (`Özel`) Security Profile Pill:** Added a 4th `Custom` (`Özel`) toggle button to the `Strict | Balanced | Flexible` segmented control in Permissions & Sharing; permission overrides automatically activate `Custom` with its hint, and clicking `Custom` directly preserves existing switch states.

# SafeBox v2.8.2 (2026-12-31)

## Türkçe

- **Güvenlik Profili İçin `Özel` (`Custom`) Seçeneği:** Güvenlik Profili satırına `Özel` (`Custom`) seçeneği eklendi; `Sıkı`, `Dengeli` veya `Esnek` profillerinden biri seçildikten sonra izin anahtarları manuel olarak değiştirildiğinde profil otomatik olarak `Özel` durumuna geçer.

## English

- **Custom Security Profile Option:** Added a `Custom` (`Özel`) option to the Security Profile row; modifying permission switches after selecting `Strict`, `Balanced`, or `Permissive` automatically switches the active profile to `Custom`.

# SafeBox v2.8.1 (2026-12-31)

## Türkçe

- **Sudo Modunda Yazılabilir OverlayFS UID/GID Eşlemesi:** `--experimental-sudo` ve yazılabilir RootFS modunda `squashfuse` bağlamalarına `-o uid=<euid>,gid=<egid>`, farklı sahip taşıyan RootFS dizinlerinde kullanılan `fuse-overlayfs` katmanına ise `squash_to_uid/squash_to_gid` eklendi; böylece misafir `root` oturumunda `/var/lib/apt/lists/partial` yazma, `apt update` ve sistem dizinlerinde dosya silme işlemleri `0400` salt-okunur `--import-file` koruması ve ana makine yalıtımı korunarak sorunsuz çalışır.
- **XFCE Uygulamalar Menüsünde SafeBox Simgesi:** Projedeki SafeBox simgesi sandbox içine salt-okunur bağlandı ve XFCE panel yapılandırmasında (`applicationsmenu` ve `whiskermenu`) `button-icon` değeri varsayılan dişli yerine SafeBox simgesine ayarlandı (ikon bulunamazsa güvenli biçimde `applications-system` varsayılanına düşer).

## English

- **Writable OverlayFS UID/GID Mapping in Sudo Mode:** Added `-o uid=<euid>,gid=<egid>` for `squashfuse` mounts and `squash_to_uid/squash_to_gid` for `fuse-overlayfs` fallback when a RootFS directory has unmapped owners, fixing `/var/lib/apt/lists/partial` writes, `apt update`, and system file deletions in guest `root` sessions while keeping `0400` read-only `--import-file` mounts and host isolation intact.
- **SafeBox Icon in XFCE Applications Menu:** Bound the SafeBox icon read-only into the sandbox and configured the XFCE panel `button-icon` (`applicationsmenu` and `whiskermenu`) to use the SafeBox icon instead of the default gear icon (with safe fallback to `applications-system` if unavailable).

# SafeBox v2.8.0 (2026-12-28)

## Türkçe

- **Gelişmiş Dosya Aktarım Sistemi:** Tekli dosya içe aktarma akışı çoklu `--import-file` kuyruğuna (en fazla 64 dosya, dosya başına en fazla 256 MiB) genişletildi; `Gtk.DropTarget` sürükle-bırak alanı, dosya türü/boyut/SHA-256 özeti, durum rozetleri (`Bekliyor` / `Kopyalanıyor` / `Tamamlandı` / `Reddedildi` / `Hata`), ilerleme çubuğu, `0400` salt-okunur hazırlama, iptal/hata anında `.tmp` temizliği ve dosya yöneticileri için `safebox-open.desktop` (`SafeBox ile Aç`, `Exec=safebox --import %F`) entegrasyonu eklendi.
- **İsteğe Bağlı Oturum Güvenlik Raporu:** Varsayılan olarak kapalı gelen, dosya içeriği veya kişisel yollar içermeyen gizlilik korumalı yerel oturum güvenlik raporu eklendi; güvenlik profili, etkin mekanizmalar, açık izinler, CPU/RAM kullanım özeti, oturum süresi, içe aktarılan/karantinaya alınan dosya sayıları, watchdog uyarıları, kapanma durumu ve güvenlik kontrolü sonuçları `0600` izinli JSON ve Cairo/PangoCairo tabanlı hafif PDF olarak dışa aktarılabilir.
- **İmzalı Güncelleme ve Tedarik Zinciri Güvenliği:** Güncelleyiciye `minisign` (Ed25519) imza doğrulama desteği eklendi (açık anahtar tanımlıyken imza eksik/bozuksa veya `minisign` yoksa fail-closed iptal; açık anahtar henüz yapılandırılmamışsa dürüst yalnızca SHA-256 bildirimi); `release.yml` içine CycloneDX 1.5 SBOM (`safebox-sbom.cdx.json`), isteğe bağlı `SHA256SUMS.txt.minisig` imzası ve genişletilmiş `actions/attest-build-provenance`, `ci.yml` içine `supply-chain-audit` (`cargo audit`) işi ve `docs/SUPPLY_CHAIN.md` rehberi eklendi.
- **RootFS Yönetim Merkezi:** `safebox-core rootfs <info|verify|clean-cache|rollback>` alt komutları ile RootFS sürümü, disk/önbellek kullanımı, temel bileşen/paket özeti, bütünlük ve bozulma tespiti, aktif oturum kilidi ve `.prev` yedeğiyle atomik değiştirme + başarısızlıkta otomatik geri alma mantığı eklendi; Ayarlar sayfasına onay diyaloglu ve ilerleme göstergeli `RootFS Yönetim Merkezi` yerleştirildi.
- **Wayland Mimari Hazırlığı (`DisplayBackend`):** `XephyrBackend` (varsayılan ve birebir korunmuş) ve `WaylandBackend` (`weston`/`cage` tespiti ve başlatmada dürüst/güvenli `Unsupported` hatası) soyutlaması ile `--display-backend <x11|wayland>` yapılandırma hazırlığı eklendi.

## English

- **Advanced File Transfer System:** Expanded single-file import into a sequential multi-file `--import-file` queue (up to 64 files, 256 MiB per file) with a `Gtk.DropTarget` drag-and-drop zone, file type/size/SHA-256 digest metadata, status badges (`Pending` / `Copying` / `Completed` / `Rejected` / `Error`), progress bar, `0400` read-only staging, safe `.tmp` cleanup on cancel/error, and `safebox-open.desktop` (`Open with SafeBox`, `Exec=safebox --import %F`) file-manager integration.
- **Optional Session Security Report:** Added an opt-in (off by default) local session security report that never records file contents or personal paths; summarizes security profile, active mechanisms, open permissions, CPU/RAM usage, session duration, imported/quarantine file counts, watchdog alerts, shutdown status, and security check results with `0600` JSON and lightweight Cairo/PangoCairo PDF export.
- **Signed Updates & Supply-Chain Security:** Added fail-closed `minisign` (Ed25519) signature verification support to the updater (aborts when a release public key is configured and the signature or `minisign` is missing/invalid; reports honest SHA-256-only status when unconfigured), CycloneDX 1.5 SBOM (`safebox-sbom.cdx.json`), optional `SHA256SUMS.txt.minisig` signing, and expanded `actions/attest-build-provenance` in `release.yml`, `supply-chain-audit` (`cargo audit`) in `ci.yml`, and `docs/SUPPLY_CHAIN.md`.
- **RootFS Management Center:** Added `safebox-core rootfs <info|verify|clean-cache|rollback>` for RootFS version, disk/cache usage, core component/package summary, integrity/corruption checks, active-session locking, and atomic replacement with `.prev` automatic rollback, paired with a confirmed `RootFS Management Center` in Settings.
- **Wayland Architectural Preparation (`DisplayBackend`):** Added a modular `DisplayBackend` abstraction keeping `XephyrBackend` (`x11`) as the preserved default and introducing a `WaylandBackend` preparation skeleton (`weston`/`cage` detection with honest/safe `Unsupported` errors) plus `--display-backend <x11|wayland>` configuration.

# SafeBox v2.7.3 (2026-12-28)

## Türkçe

- **Sol Alt Çubukta Renkli Güncelleme Durumu:** Sol alt sürüm bilgisi nötr sürüm metni ve ayrı durum etiketi olarak bölündü; açık ve koyu temada yüksek kontrastlı CSS sınıflarıyla `Güncel` yeşil (`.sb-update-current`), `Güncel değil` kırmızı (`.sb-update-outdated`) olarak renklendirildi.
- **`Hakkında` Sayfasında `Sürüm ve Güncelleme` Bölümü:** `Sistem ve Altyapı` ile `Bağlantılar` arasına canlı güncelleme durumunu gösteren `Sürüm ve Güncelleme` grubu, arka planda çalışan manuel `Güncellemeleri Kontrol Et` düğmesi ve yalnızca yeni sürüm bulunduğunda görünen `Güncelle` düğmesi eklendi.
- **Kullanıcı Onaylı ve Doğrulanmış Güncelleme Motoru:** `Güncelle` seçildiğinde `Adw.MessageDialog` ile onay alan; `deb` kurulumlarında resmi GitHub Releases HTTPS URL ön eki ve `SHA256SUMS.txt` (`hmac.compare_digest`) özet doğrulaması sonrası `pkexec apt install -y` çalıştıran, `git` depolarında kirli çalışma ağacı denetimiyle `git pull --ff-only` ve `cargo build` uygulayan, `snap` ve diğer ortamlarda güvenli yönlendirme sunan güncelleme motoru eklendi.

## English

- **Color-Coded Sidebar Update Status:** Split the sidebar footer into neutral version text and a dedicated status label styled with high-contrast light/dark CSS classes (`Up to date` in green via `.sb-update-current`, `Update available` in red via `.sb-update-outdated`).
- **`Version & Updates` Section in `About`:** Added a `Version & Updates` group between `System & Infrastructure` and `Links` showing live version/update status, a background manual `Check for Updates` button, and an `Update` button shown only when an update is available.
- **User-Confirmed Verified Updater Engine:** Added an `Adw.MessageDialog`-confirmed updater supporting `deb` packages (official GitHub Releases HTTPS URL validation, `SHA256SUMS.txt` verification with `hmac.compare_digest`, and `pkexec apt install -y`), clean `git` checkouts (`git pull --ff-only` and `cargo build`), `snap` refresh instructions, and fallback release page navigation.

# SafeBox v2.7.2 (2026-12-28)

## Türkçe

- **Genel Bakış Kartı Çalışma Durumu ve Dinamik Alt Satır:** `safebox-core` oturumu `running=True` olarak raporladığında `_busy_starting` ve `_busy_importing` bayrakları temizlenerek kart başlığının `Sanal alan başlatılıyor…` yazısında takılı kalması giderildi (`Sanal alan çalışıyor`); alt durum satırı da aktif oturum bilgileriyle (`Ekran`, `PID`, çözünürlük, RAM) dinamik olarak güncellenir.
- **`tmpfs` Depolama Açıklaması ve `MemAvailable` Tabanlı RAM Uyarısı:** `Kaynak ve Ekran` bellek açıklamasında `/home/safebox` ve `/tmp` bağlamalarının bellek içi `tmpfs` olduğu (çekirdek `%50 MemTotal` varsayılan kapasitesi ve cgroup RAM sınırına tabi) açıkça belirtildi; RAM üst sınırı uyarısı `/proc/meminfo` `MemAvailable` değerini de denetleyecek şekilde (`>= %90 MemAvailable` veya `>= %80 MemTotal`) genişletildi.
- **`Xephyr` Pencere Başlığı Yerelleştirmesi ve Dock Kimliği:** `Xephyr` pencere başlığı `SAFEBOX_LANG` (`LC_ALL`/`LANG` yedekli) değerine göre Türkçe (`SafeBox Güvenli Çalışma Alanı (:10)`) ve İngilizce (`SafeBox Secure Workspace (:10)`) olarak yerelleştirildi; desteklenen sistemlerde `-name SafeBoxWorkspace` (`WM_CLASS`) atanarak `NoDisplay=true` `safebox-workspace.desktop` tanımıyla GNOME dock üzerinde SafeBox adı ve ikonuyla görünmesi sağlandı.

## English

- **Overview Running State & Dynamic Session Footer:** Cleared `_busy_starting` and `_busy_importing` once `safebox-core` reports `running=True`, fixing the Overview hero card getting stuck on `Starting sandbox…` (`Sandbox is running`) and updating the footer dynamically with active session details (`Display`, `PID`, resolution, RAM).
- **`tmpfs` Storage Clarification & `MemAvailable` RAM Headroom Warning:** Clarified in `Resources & Display` that `/home/safebox` and `/tmp` are in-memory `tmpfs` mounts (~50% kernel `MemTotal` default capacity, bounded by cgroup RAM), and expanded the high-RAM warning to check `/proc/meminfo` `MemAvailable` (`>= 90% MemAvailable` or `>= 80% MemTotal`).
- **Localized `Xephyr` Window Title & Dock Branding:** Localized the `Xephyr` window title via `SAFEBOX_LANG` (`LC_ALL`/`LANG` fallback) to `SafeBox Güvenli Çalışma Alanı (:10)` / `SafeBox Secure Workspace (:10)`, set `-name SafeBoxWorkspace` (`WM_CLASS`) when supported, and packaged a `NoDisplay=true` `safebox-workspace.desktop` entry for proper GNOME dock name and icon matching.

# SafeBox v2.7.1 (2026-12-27)

## Türkçe

- **Çekirdek `EPIPE` Koruması ve CLI Bayrak Doğrulaması:** `safebox-core` içindeki `stdout`/`stderr` ve `RuntimeGuard::cleanup()` çıktı çağrıları `BrokenPipe` (`EPIPE`) hatasını sessizce yutacak şekilde korundu; `--rootfs`, `--share-dir` ve `--import-file` seçeneklerinin `-` ile başlayan sonraki bayrağı değer olarak yutması engellendi (`108` çıkış kodu).
- **Güvenli Günlük Okuma (FIFO / Symlink) ve Oturum Bazlı Hata Raporlama:** `read_recent_engine_log()` çağrısı `O_RDONLY | O_NOFOLLOW | O_NONBLOCK` ve `fstat` (düzenli dosya ve sahip UID) doğrulamasıyla kilitlenme ve symlink istismarlarına karşı sertleştirildi; hata diyalogları paylaşımlı eski günlük satırları yerine o oturumdan yakalanan çıktıları kullanır ve `107` çıkış kodunda `systemd-run` kaynaklı `"failed to connect to bus"` tanısını korur.
- **`Başlat`/`Durdur` Yarış Durumu ve `_closing` Korumaları:** Her başlatmaya tekil `_launch_id` ve iptal kontrolü eklenerek hızlı başlat/durdur geçişlerindeki yarış durumu giderildi; pencere kapanışı sonrasında tetiklenebilecek `GLib.idle_add` geri çağırımlarına `_closing` koruması eklendi.
- **Libadwaita 1.2.2 Koyu Tema Uyumu (`@sb_*`):** `style.css` içindeki global Libadwaita `@define-color` ezme satırları kaldırılarak tüm renkler `window.safebox-main` kapsamında `@sb_*` değişkenlerine taşındı ve koyu tema `entry` kuralı eklendi (Pardus 23 / Debian 12 uyumu korundu).
- **`Esnek` Profil Akışı, Pango Markup ve `_combo_value` Güvenliği:** `Host RO` veya manuel izin değişimlerinde `"Profil: Seçilmedi"` kilidinin oluşması engellendi, profil düğmesi geçiş kontrolü `active_profile_name` üzerine alındı, `profile_required_body` yönlendirmesi ve `pids_limit_2048` (`Esnek` / `Flexible`) metinleri düzeltildi; satırlarda `set_use_markup(False)`, grup başlıklarında `GLib.markup_escape_text` ve `_combo_value` içinde `INVALID_LIST_POSITION` sınır kontrolü uygulandı.
- **Tanılama, `ram_mb` `test ultra` ve Güncelleme Kontrolü:** `collect_health_diagnostics()` bozuk RootFS (`rootfs_ok == False`) durumunda yanlış `[OK]` üretmeyecek şekilde düzeltildi; `taskset`, `dbus-run-session`, `squashfuse`/`unsquashfs` kontrolleri ve `getpass.getuser()` `KeyError` yedeği eklendi; `safebox_diagnostics.py` içinde `memory.max` kontrolü `ram_mb * 1024**2` üzerinden hesaplanır; güncelleme kontrolü 512 KiB okuma sınırı, `HTTPException` yakalama, etkileşimsiz `git ls-remote` ve `"Çevrimdışı"` / `"Kontrol edilemedi"` ayrımıyla sertleştirildi.
- **Misafir Ortamı, RootFS Paketleri ve CI / Sürüm Akışları:** `guest-init` içinde `--experimental-sudo` etkinken `$HOME/.local/bin/sudo` sarmalayıcısı koşulsuz yazılır ve tarayıcı algılamasına `chromium`/`google-chrome`/`epiphany-browser` yedekleri eklendi; `safebox-setup` paket listesine `python3`, `x11-utils`, `libglib2.0-bin`, `libgl1-mesa-dri` ve `fonts-noto-core` eklendi; `ci.yml` içine `debian:bookworm` GUI duman testi ve `release.yml` içine gerçek `dist/PKGBUILD` `sha256sums` güncellemesi, tüm hedeflerde `MAX_GLIBC` kontrolü ve `.deb` `style.css` doğrulaması eklendi.

## English

- **Core `EPIPE` Protection & CLI Flag Validation:** Protected `safebox-core` `stdout`/`stderr` output and `RuntimeGuard::cleanup()` against `BrokenPipe` (`EPIPE`) panics, and rejected missing values followed by another `-` flag for `--rootfs`, `--share-dir`, and `--import-file` (exit code `108`).
- **Safe Engine Log Reading (FIFO / Symlink) & Per-Session Error Reporting:** Hardened `read_recent_engine_log()` with `O_RDONLY | O_NOFOLLOW | O_NONBLOCK` and `fstat` regular-file/owner validation; error dialogs now prefer per-session captured output over stale shared log lines and preserve `systemd-run` `"failed to connect to bus"` classification on exit code `107`.
- **Start/Stop Race Fix & `_closing` Guards:** Added monotonic `_launch_id` tracking and cancellation checks around sandbox startup/shutdown, plus `_closing` guards on `GLib.idle_add` callbacks to avoid post-close UI updates.
- **Libadwaita 1.2.2 Dark Theme Compatibility (`@sb_*`):** Removed global Libadwaita `@define-color` overrides from `style.css`, scoped custom palette variables under `@sb_*` within `window.safebox-main`, and added dark-mode `entry` styling for Pardus 23 / Debian 12 compatibility.
- **`Flexible` Profile Flow, Pango Markup & `_combo_value` Safety:** Prevented `"Profile: Not selected"` lockouts on `Host RO` or manual toggle changes, switched profile button toggle checks to `active_profile_name`, updated `profile_required_body` and `pids_limit_2048` (`Flexible`) labels, applied `set_use_markup(False)` / `GLib.markup_escape_text`, and guarded `_combo_value` against `INVALID_LIST_POSITION`.
- **Diagnostics, `ram_mb` `test ultra` & Update Check Hardening:** Fixed false `[OK]` on corrupt RootFS (`rootfs_ok == False`), added `taskset`, `dbus-run-session`, `squashfuse`/`unsquashfs` checks and a `getpass.getuser()` `KeyError` fallback, matched `memory.max` against `ram_mb * 1024**2` in `safebox_diagnostics.py`, and hardened update checks with a 512 KiB read cap, `HTTPException` handling, non-interactive `git ls-remote`, and distinct `Offline` / `Check failed` states.
- **Guest Init, RootFS Packages & CI / Release Workflows:** Unconditionally installed `$HOME/.local/bin/sudo` under `--experimental-sudo` and added `chromium`/`google-chrome`/`epiphany-browser` fallbacks in `guest-init`; added `python3`, `x11-utils`, `libglib2.0-bin`, `libgl1-mesa-dri`, and `fonts-noto-core` to `safebox-setup`; added a `debian:bookworm` GUI smoke job to `ci.yml` and real `dist/PKGBUILD` `sha256sums`, all-target `MAX_GLIBC` checks, and `.deb` `style.css` verification to `release.yml`.

# SafeBox v2.7.0 (2026-12-27)

## Türkçe

- **Modern Açık Tema Arayüzü:** 6 sayfalık düz, keskin kenarlıklı modern açık tema tasarımı ve uyumlu koyu tema karşılığı eklendi (`usr/share/safebox/style.css`); GTK 4.8.3 / Libadwaita 1.2.2 (Debian 12 / Pardus 23) uyumluluğu için yalnızca `load_from_data` kullanıldı.
- **Salt-Okunur Genel Bakış ve Dinamik Sistem Tespiti:** `Genel Bakış` sayfasındaki 4 özet satırı tamamen salt-okunur ve tıklanamaz hâle getirildi; `Hakkında` sayfasındaki `Hedef Sistem` satırı `/etc/os-release` üzerinden çalışan işletim sistemini dinamik olarak gösterir.
- **Gelişmiş Arka Plan Tanılama Sağlık Taraması:** `Tanılama` butonu artık `safebox-core` sürüm/bayrak uyumu, kritik sistem araçları, `/dev/fuse` ve userns izinleri, RootFS / `settings.json` bütünlüğü ve önceki motor günlüğü hatalarını arka planda tarayarak `[BİLGİ]`, `[OK]`, `[UYARI]`, `[HATA]` etiketleri ve çözüm önerileriyle konsola yazar.
- **Periyodik Güncelleme Durumu Kontrolü:** Sol kenar çubuğu alt etiketi standart kütüphane (`urllib.request`) ile periyodik olarak sürüm kontrolü yapar ve `Güncel` / `Güncel değil` / `Çevrimdışı` durumunu gösterir.
- **Esnek Profil Etiketi:** Arayüzdeki `"Geliştirici"` profil görünüm etiketi `"Esnek"` (`Flexible`) olarak güncellendi; iç `dev` profil kimliği ve yapılandırma uyumluluğu korundu.

## English

- **Modern Light Theme UI:** Redesigned the 6-page GTK4/Libadwaita control center with a flat modern light theme and matching dark mode (`usr/share/safebox/style.css`), keeping full GTK 4.8.3 / Libadwaita 1.2.2 compatibility via `load_from_data`.
- **Read-Only Overview & Dynamic OS Detection:** Made the 4 Overview summary rows strictly read-only and non-clickable, and updated the About `Target System` row to detect the running OS dynamically from `/etc/os-release`.
- **Expanded Background Diagnostics Health Scan:** Running Diagnostics now performs a non-blocking background health scan covering `safebox-core` version/flag compatibility, required system tools, `/dev/fuse` and userns checks, RootFS and `settings.json` integrity, and recent engine log errors with `[INFO]`, `[OK]`, `[WARN]`, and `[ERROR]` tags.
- **Periodic Update Status Check:** Replaced the static sidebar footer with a periodic stdlib-only update status indicator (`Up to date` / `Update available` / `Offline`) without blocking startup or modifying local files.
- **Flexible Profile Label:** Renamed the developer profile display label to `Flexible` (`Esnek` in Turkish) while keeping the internal `dev` profile identifier unchanged.

# SafeBox v2.6.4

## Türkçe

- **Güvenli `fuse-overlayfs` Takibi ve Temizliği:** `/proc/self/mountinfo` satırlarındaki sekizli kaçışlar (`\040` vb.) çözülerek boşluklu yollarda mount tespiti düzeltildi; `fuse-overlayfs` seçeneklerinde `,`, `:` ve `\` kaçışlandı; bağlanan hedefler artımlı olarak kaydedilir, başarısız ayırma sonrası kayıt korunur ve altında aktif FUSE bağlaması varken `remove_dir_all` reddedilir.
- **Doğru Hata Raporlaması (Yanıltıcı `107` Kapatıldı):** `systemd-run` kapsamı başladıktan sonraki (`Running scope as unit:`) veya `bwrap:` öneki olmayan AppArmor kullanıcı ad alanı hataları artık yanıltıcı Cgroup / `systemd-run` (`107`) yerine gerçek çıkış koduyla raporlanır.
- **Dış Komut Zaman Aşımları & Multi-UID `utc.tzif`:** `fuse-overlayfs`, `xlsclients`, `fusermount3`/`umount` ve `squashfuse` çağrıları kısa zaman aşımlarıyla sınırlandı; `unsquashfs` kısa zaman aşımı olmadan `SIGINT`/`SIGTERM` ile temiz kesilebilir hâle getirildi; `/run/safebox/utc.tzif` (`0700` `mock_etc` içinde `0644`) Multi-UID `UID 1000` için okunabilir yapıldı.
- **Arayüz ve Kararlılık İyileştirmeleri:** CPU/RAM adım kutusunda ASCII dışı rakam (`²`) çökmesi giderildi, `F11`/`Esc` tam ekran kısayolları düzenleme alanları ve değiştirici tuşlar için korundu, profil geçişlerinde tüm oturum anahtarları ve `Seccomp`/`Tam ekran` tutarlılığı sağlandı, günlüklerde RAM MB hassasiyetiyle gösterildi ve CI mock betikleri sıkılaştırıldı.

## English

- **Hardened `fuse-overlayfs` Tracking & Cleanup:** Decodes `/proc/self/mountinfo` octal escapes (`\040`, etc.) so paths with spaces are detected accurately, escapes `,`, `:`, and `\` in `fuse-overlayfs` options, persists mountpoints incrementally, preserves stuck mount entries on partial unmount failure, and refuses `remove_dir_all` while any active sub-mount exists under `overlay-session`.
- **Accurate Non-Cgroup Error Reporting:** Failures after `systemd-run` scope startup (`Running scope as unit:`) or AppArmor userns denials without a `bwrap:` prefix now report their real exit code instead of a misleading Cgroup / `systemd-run` (`107`) error.
- **Bounded Helper Commands & Multi-UID `utc.tzif`:** Added bounded timeouts to `fuse-overlayfs`, `xlsclients`, `fusermount3`/`umount`, and `squashfuse`; made `unsquashfs` cleanly interruptible on `SIGINT`/`SIGTERM` without a short timeout; set `mock_etc/localtime` to `0644` (inside `0700` `mock_etc`) so non-root UIDs in Multi-UID mode can read `/run/safebox/utc.tzif`.
- **GUI & Reliability Polish:** Fixed `ValueError` on non-ASCII Unicode digits (`²`) in CPU/RAM steppers, guarded `F11`/`Esc` fullscreen shortcuts against modifiers and focused `Gtk.Editable` widgets, kept profile/Seccomp/fullscreen controls consistent, logged RAM in MB precision, and tightened CI mock scripts.

# SafeBox v2.6.3

## Türkçe

- **Kesin `/etc/localtime` ve `/etc/timezone` Düzeltmesi (`bwrap 0.8.0` / `fuse-overlayfs`):** `--identity-mask` açıkken `bwrap` seviyesinde `/etc/localtime` ve `/etc/timezone` üzerine artık hiç `--ro-bind` eklenmez; UTC TZif2 dosyası her zaman garanti `tmpfs` yolu `/run/safebox/utc.tzif` üzerine bağlanır, `TZ=UTC` (veya `/usr/share/zoneinfo/UTC` yoksa `TZ=:/run/safebox/utc.tzif`) D-Bus aktivasyon ortamı dahil aktarılır ve yalnızca `/etc` yazılabilir katmandaysa `guest-init` içinde `ln -sf /run/safebox/utc.tzif /etc/localtime` uygulanır. `is_safe_rootfs_bind_target` yalnızca `symlink_metadata()` ile gerçek dosya (symlink olmayan) hedefleri kabul edecek şekilde sıkılaştırıldı.
- **`systemd-run` Günlük Etiketi:** `Running scope as unit:` başlangıç satırı artık `[MİSAFİR]` yerine `[BİLGİ]` olarak sınıflandırılır.

## English

- **Root-Cause `/etc/localtime` & `/etc/timezone` Fix (`bwrap 0.8.0` / `fuse-overlayfs`):** Under `--identity-mask`, `bwrap` no longer adds any direct `--ro-bind` onto `/etc/localtime` or `/etc/timezone`; the UTC TZif2 file is always bound onto tmpfs `/run/safebox/utc.tzif`, `TZ=UTC` (or `TZ=:/run/safebox/utc.tzif` when `/usr/share/zoneinfo/UTC` is absent) is propagated including D-Bus activation, and `guest-init` runs `ln -sf /run/safebox/utc.tzif /etc/localtime` only when `/etc` is writable. Tightened `is_safe_rootfs_bind_target()` to accept only real regular files via `symlink_metadata()` without following symlinks.
- **`systemd-run` Log Classification:** `Running scope as unit:` startup messages are now classified as `[BİLGİ]` instead of `[MİSAFİR]`.

# SafeBox v2.6.2

## Türkçe

- **Güvenli `/etc/localtime` ve `/etc/timezone` Bağlaması:** `--identity-mask` açıkken UTC TZif2 dosyası garanti bir `tmpfs` konumuna (`/run/safebox/utc.tzif`) bağlanır; RootFS içindeki `/etc/localtime` kırık veya eksik symlink ise `bwrap`'ın eski sürümlerinde (`bwrap 0.8.0` / Pardus 23) çökmeye yol açan doğrudan bağlama atlanır, yazılabilir `/etc` (`fuse-overlayfs` / OverlayFS) altında `guest-init` içinde güvenle güncellenir ve `TZ=UTC` ile kesintisiz devam edilir.
- **Oturum Günlüğü Seviyesi (`[MİSAFİR]`):** Misafir uygulamaların (`Thunar`, `Firefox`, `dbus-daemon` vb.) çalışma sırasındaki `stderr` çıktıları artık `[ERROR] systemd-run:` yerine `[MİSAFİR]` olarak gösterilir; `Sandbox: CanCreateUserNamespace() clone() failure: EPERM` satırı ilk görüldüğünde güvenlik kuralları gevşetilmeden tek seferlik Türkçe bilgilendirme eklenir.
- **Doğru `bwrap` Hata Raporlaması:** `systemd-run` içindeki bir `bwrap:` hatası artık yanıltıcı `Cgroup v2 / systemd-run (Hata kodu: 107)` yerine gerçek `bwrap` hata satırıyla raporlanır.
- **Belge Güncellemesi:** İndirme tablolarında Debian 13 paketinin yanına **Pardus 25** uyumluluk notu eklendi.

## English

- **Safe `/etc/localtime` & `/etc/timezone` Binding:** Under `--identity-mask`, the UTC TZif2 file is always bound onto tmpfs (`/run/safebox/utc.tzif`); `/etc/localtime` and `/etc/timezone` are only bind-mounted when the RootFS target resolves to an existing regular file, preventing `bwrap 0.8.0` crashes on broken/missing symlinks while updating writable `/etc` safely in `guest-init`.
- **Guest Log Level (`[MİSAFİR]`):** Runtime stderr from guest applications (`Thunar`, `Firefox`, `dbus-daemon`, etc.) is classified as `[MİSAFİR]` instead of `[ERROR] systemd-run:`, with a one-time explanation when nested user namespace creation is intentionally blocked (`EPERM`).
- **Accurate `bwrap` Failure Reporting:** `bwrap:` startup failures inside `systemd-run` are now reported with the actual `bwrap` error line instead of a misleading Cgroup v2 / `systemd-run` exit code `107`.
- **Documentation:** Added **Pardus 25** alongside Debian 13 in the release download tables.

# SafeBox v2.6.1

## Türkçe

- **Ortalanmış CPU ve Bellek (MB) Seçicileri & Sistem Sınırı Kontrolü:** `[-][sayı][+]` biçiminde klavyeden sayı girilebilen CPU ve MB cinsinden RAM seçicileri eklendi; hem arayüzde hem `safebox-core` arka ucunda gerçek sistem CPU çekirdek sayısı ve `/proc/meminfo` `MemTotal` sınırları zorunlu olarak doğrulanır.
- **Yüksek Çözünürlüklü Simgeler:** Temiz vektör `safebox.svg` kaynağından `16x16`–`512x512` arası 10 boyutta `hicolor` PNG simgeleri üretilip `.deb` (`gtk-update-icon-cache` dahil) ve Arch `PKGBUILD` paketlerine eklendi.
- **Xephyr Pencere Büyütme & Tam Ekran:** `Xephyr -resizeable` desteği denetlenir ve misafir `xrandr` boyut izleyici ile pencere büyütülünce siyah ölü şerit oluşması giderildi; ana pencereye `F11` / `Esc` tam ekran düğmesi ve Xephyr için **"Tam ekran başlat"** (`--fullscreen`) seçeneği eklendi.
- **Çakışan Ayarlar, `TZ=UTC` ve `fuse-overlayfs` + Multi-UID:** Ağ açıkken yerel ağ kısıtı, deneysel `sudo` açıkken ek dosya erişim kilidi pasif/kapalı gösterilir ve çakışma kalkınca önceki tercih geri yüklenir; `identity_mask` için UTC `/etc/localtime` + D-Bus `TZ` aktarımı ve `fuse-overlayfs` + Multi-UID için güvenli tek-UID geri düşüşü eklendi.

## English

- **Centered CPU & Memory (MB) Steppers with Host Limit Enforcement:** Replaced CPU and memory controls with linked `[-][number][+]` steppers (MB precision for RAM, 80% headroom warning) backed by host CPU and `/proc/meminfo` `MemTotal` clamping in both the GUI and `safebox-core`.
- **High-Resolution Hicolor Icons:** Rendered 10 PNG icon sizes (`16x16` through `512x512`) from pure-vector `safebox.svg` and packaged them in `.deb` (with `gtk-update-icon-cache`) and Arch `PKGBUILD`.
- **Xephyr Dynamic Resizing & Fullscreen:** Added `Xephyr -resizeable` capability probing, a lightweight guest `xrandr` resize watcher to eliminate black dead strips on window resize, a main-window fullscreen button (`F11` / `Esc`), and a **"Start fullscreen"** (`--fullscreen`) option for Xephyr.
- **Conflicting Toggle Gating, `TZ=UTC`, and `fuse-overlayfs` + Multi-UID:** Automatically disables/clears conflicting toggles (`strict-seccomp` when network is on, `landlock` when experimental `sudo` is on) and restores prior choices when re-enabled; binds UTC `/etc/localtime` and exports `TZ` over D-Bus under `--identity-mask`, and safely falls back to single-UID sudo when `fuse-overlayfs` is active.

# SafeBox v2.6.0

## Türkçe

- **Eski Bubblewrap İçin Gerçek `fuse-overlayfs` Yedek Motoru:** `--overlay-src` desteği bulunmayan eski `bwrap` sürümlerinde (Debian 12 / Pardus 23) oturumluk yazılabilir katman (`--experimental-writable`) için gerçek `fuse-overlayfs` yedek motoru eklendi; yeni `bwrap` sürümlerinde (Debian 13, Ubuntu 24.04+, Arch Linux) yerel `bwrap --overlay` yolu korunur. Oturum kapanışında ve hata/durdurma yollarında `fusermount3` ile güvenli ayırma ve temizlik uygulanır; `fuse-overlayfs` hem `.deb` hem Arch `PKGBUILD` bağımlılıklarına eklendi.
- **Sadeleştirilmiş Arayüz ve Metinler:** Canlı İzolasyon Skoru arayüz öğeleri ve hesaplayıcısı kaldırılırken arka plandaki tüm gerçek güvenlik özellikleri ve Watchdog olay günlüğü korundu. Yeni güvenlik ayarlarının Türkçe ve İngilizce başlık ve açıklamaları günlük, anlaşılır dile sadeleştirildi.
- **Uygulama Kimliği ve Simge Düzeltmesi:** Masaüstü panelinde `python3` olarak görünme ve eksik pencere simgesi sorunu `GLib.set_prgname("com.winexe.safebox")`, `GLib.set_application_name("SafeBox")`, `Gtk.Window.set_default_icon_name("safebox")` ve `StartupWMClass=com.winexe.safebox` eşleşmesiyle giderildi.

## English

- **Real `fuse-overlayfs` Fallback Engine for Older Bubblewrap:** Added a `fuse-overlayfs` fallback engine for ephemeral writable overlays (`--experimental-writable`) on systems with older `bwrap` lacking `--overlay-src` (e.g., Debian 12 / Pardus 23), while keeping native `bwrap --overlay` on Debian 13, Ubuntu 24.04+, and Arch Linux. Includes safe `fusermount3` unmounting/cleanup on exit, errors, and `stop`, and declares `fuse-overlayfs` in both `.deb` and Arch `PKGBUILD` dependencies.
- **Simplified UI & Everyday Wording:** Removed the Live Isolation Score UI and helper while keeping all real underlying security controls and Watchdog event logging intact. Simplified Turkish and English titles and descriptions for the layered security toggles.
- **Application Name & Icon Fix:** Fixed the `python3` taskbar name and missing icon by setting `GLib.set_prgname("com.winexe.safebox")`, `GLib.set_application_name("SafeBox")`, `Gtk.Window.set_default_icon_name("safebox")`, and `StartupWMClass=com.winexe.safebox`.

# SafeBox v2.5.0

## Türkçe

- **İsteğe Bağlı (Opt-in) Katmanlı Güvenlik Özellikleri (1–3. Dalga):**
  - **Canlı İzolasyon Skoru ve Watchdog Olay Günlüğü:** 0–100 puanlı salt-okunur risk/koruma kırılımı; `pids.events`, `memory.events` ve pano kırpma/ANSI-BiDi temizleme olayları Watchdog günlüğünde raporlanır.
  - **Cgroup v2 DoS Ayarları ve Süreç Sertleştirmesi:** Yapılandırılabilir `--pids-max` (`512` / `1536` / `2048`), `--disable-swap` / `--allow-swap`, `RLIMIT_CORE=0` (soft+hard) ve ağ kapalıyken `AF_INET`/`AF_INET6` soketlerini kesen opt-in `--strict-seccomp` eklendi.
  - **Kimlik/İz Maskeleme (`--identity-mask`) ve Pano Boyut Seçici:** Oturumluk rastgele hostname, `TZ=UTC`, `C.UTF-8` ve seçilebilir `64 KiB` / `256 KiB` / `1 MiB` pano sınırı eklendi.
  - **Kontrollü Çıkış / Karantina Klasörü (`--quarantine-export`):** FD-tabanlı `openat` + `O_NOFOLLOW`, `fstat` doğrulaması, kota sınırları ve `0600` (çalıştırma bitsiz) çıktı ile `~/SafeBox-Karantina/<UTC-id>/` aktarımı eklendi.
  - **Guest Landlock LSM (`--landlock`) ve Exec Öncesi `--non-dumpable`:** Guest `python3` + `ctypes` (`guest_landlock.py`) üzerinden ABI v1–v4 Landlock desteği (desteklenmeyen çekirdekte ve `experimental_sudo` altında zarif geri düşüşlü).
- **Çoklu Dağıtım Desteği ve Paketleme:**
  - GTK4/Libadwaita arayüzü `Libadwaita >= 1.2` uyumluluğuna geçirildi (Debian 12 / Pardus 23 / Debian 13 / Ubuntu 22.04+ / 24.04+ / Arch Linux).
  - `.deb` paketleri `-Zxz` sıkıştırma ile üretilir; Debian 12, Pardus 23, Debian 13, Ubuntu 24.04+ ve Arch Linux (`pkg.tar.zst` + `PKGBUILD`) için temiz kurulum testli çoklu dağıtım sürüm hattı eklendi.

## English

- **Opt-in Layered Security Features (Waves 1–3):**
  - **Live Isolation Score & Watchdog Event Log:** Non-blocking 0–100 score with per-setting explanations, plus cgroup v2 `pids.events`/`memory.events` and clipboard truncation/sanitization event reporting.
  - **Cgroup v2 DoS Controls & Process Hardening:** Configurable `--pids-max` (`512` / `1536` / `2048`), `--disable-swap` / `--allow-swap`, `RLIMIT_CORE=0` (soft+hard), and opt-in `--strict-seccomp` (`AF_INET`/`AF_INET6` denial when network is off).
  - **Identity/Trace Masking (`--identity-mask`) & Clipboard Size Selector:** Per-session random hostname, `TZ=UTC`, `C.UTF-8`, and `64 KiB` / `256 KiB` / `1 MiB` clipboard size limits.
  - **Controlled Exit / Quarantine Outbox (`--quarantine-export`):** FD-relative `openat` + `O_NOFOLLOW` + `fstat` validation with quotas and `0600` (non-exec) export into `~/SafeBox-Karantina/<UTC-id>/`.
  - **Guest Landlock LSM (`--landlock`) & Pre-exec `--non-dumpable`:** Guest `python3` + `ctypes` (`guest_landlock.py`) supporting Landlock ABI v1–v4 with graceful fallback on unsupported kernels and under `experimental_sudo`.
- **Multi-Distro Compatibility & Packaging:**
  - Migrated GTK4/Libadwaita UI to `Libadwaita >= 1.2` (Debian 12 / Pardus 23 / Debian 13 / Ubuntu 22.04+ / 24.04+ / Arch Linux).
  - Switched `.deb` compression to `-Zxz` and added a multi-distro release pipeline with real clean-install verification for Debian 12, Pardus 23, Debian 13, Ubuntu 24.04+, and Arch Linux.

# SafeBox v2.4.0

## Türkçe

- **İzolasyon Sıkılaştırmaları (Fail-Closed & Soket/Çekirdek Koruması):**
  - `rootfs.squashfs` eksik veya bozuk olduğunda `Host Read-Only` moduna sessiz düşüş kaldırıldı; hem `safebox-core` hem GUI varsayılanı koşulsuz `Isolated RootFS` olup eksik/bozuk imajda `EXIT_MISSING_ROOTFS (105)` ile fail-closed durur.
  - `Isolated RootFS` + `NET=1` modunda ana makine `/run/systemd/resolve` dizini bağlaması kaldırılarak `io.systemd.Resolve` ve `io.systemd.Resolve.Monitor` varlink soketlerinin sızıntısı kapatıldı; yalnızca doğrulanmış düzenli `resolv.conf` dosyası salt-okunur bağlanır.
  - Seccomp cBPF filtresine `x86_64` ve `aarch64` için `ioctl(TIOCSTI)` (`0x5412`) ve `ioctl(TIOCLINUX)` (`0x541C`) engeli (`EPERM`) eklendi.
  - `guest-init` içinde savunma derinliği olarak `LD_LIBRARY_PATH`, `LD_PRELOAD`, `PYTHONPATH`, `SNAP*`, `FLATPAK*` ve ana makine oturum/soket değişkenleri sıfırlanıp `PATH`, `XDG_DATA_DIRS` ve `XDG_CONFIG_DIRS` yalnızca RootFS yollarıyla kurulur.
  - `TZ` ortam değişkeni için sıkı IANA saat dilimi doğrulaması, ses soketlerinde `symlink_metadata` + UID sahiplik denetimi ve kapsamlı izolasyon/sızıntı testleri eklendi.
- **Varsayılan Başlatıcılar ve Masaüstü Düzeltmeleri:**
  - Masaüstü, XFCE paneli ve `~/.local/share/applications` altındaki tüm varsayılan `.desktop` kısayolları `0755` izin ve doğrulanmış `gio` `metadata::xfce-exe-checksum` ile güvenilir işaretlenir (`trust_default_desktop_files`).
  - `monitor.desktop` ikonu `org.xfce.taskmanager` olarak düzeltildi, `scripts/build-rootfs.sh` içine `libglib2.0-bin` eklendi ve `SAFEBOX_LANG`/`LC_ALL`/`LC_MESSAGES` değerlerinin D-Bus/XFCE oturumuna aktarımı sağlandı.
- **Bilinen Teknik Sınır:** SafeBox ana makinenin Linux çekirdeğini paylaşır (tam donanım sanallaştırması değildir). `NET=1` (`--share-net`) etkin profillerde (`Dengeli`, `Geliştirici`) ana makine ağ ad alanı ile birlikte soyut Unix soketleri ve `localhost` paylaşılır; tam ağ ve soyut soket izolasyonu için `Sıkı` profilini kullanın.

## English

- **Isolation Hardening (Fail-Closed & Socket/Kernel Defense):**
  - Removed silent fallback to `Host Read-Only` when `rootfs.squashfs` is missing or corrupt; both `safebox-core` and the GUI now default unconditionally to `Isolated RootFS` and fail closed with `EXIT_MISSING_ROOTFS (105)`.
  - Eliminated host `/run/systemd/resolve` directory bind-mounting in `Isolated RootFS` + `NET=1` mode to prevent leaking `io.systemd.Resolve` and `io.systemd.Resolve.Monitor` varlink sockets; only the canonical regular `resolv.conf` file is mounted read-only.
  - Added `ioctl(TIOCSTI)` (`0x5412`) and `ioctl(TIOCLINUX)` (`0x541C`) `EPERM` filtering to the Seccomp cBPF program on both `x86_64` and `aarch64`.
  - Added defense-in-depth environment sanitization in `guest-init` (clearing `LD_LIBRARY_PATH`, `LD_PRELOAD`, `PYTHONPATH`, `SNAP*`, `FLATPAK*`, and host session/socket variables, and rebuilding `PATH`, `XDG_DATA_DIRS`, and `XDG_CONFIG_DIRS` strictly from RootFS paths).
  - Tightened `TZ` validation to safe IANA timezone names, enforced `symlink_metadata` + UID ownership checks on audio sockets, and added isolation/leakage regression tests.
- **Default Launchers & Desktop Fixes:**
  - Trusted all default `.desktop` launchers (Desktop, XFCE panel, and `~/.local/share/applications`) with `0755` permissions and verified `gio` `metadata::xfce-exe-checksum` metadata (`trust_default_desktop_files`).
  - Fixed `monitor.desktop` icon to `org.xfce.taskmanager`, included `libglib2.0-bin` in `scripts/build-rootfs.sh`, and forwarded `SAFEBOX_LANG`/`LC_ALL`/`LC_MESSAGES` into the D-Bus/XFCE session.
- **Known Technical Boundary:** SafeBox shares the host Linux kernel (it is not a hardware VM). When `NET=1` (`--share-net`) is enabled (`Balanced`, `Developer`), the host network namespace—including abstract Unix sockets and `localhost`—is shared; use the `Strict` profile for full network and abstract-socket isolation.

# SafeBox v2.3.0

## Türkçe

- **Tek Masaüstü (XFCE):** Gömülü RootFS ve GUI masaüstü seçimi yalnızca **XFCE** olacak şekilde sadeleştirildi; Cinnamon 2D kaldırıldı (eski `cinnamon`/`cinnamon2d` ayarları geriye dönük uyumluluk için XFCE'ye yönlendirilir).
- **Multi-UID Kullanıcı Ad Alanı ve Güvenli Tek-UID Fallback (`--experimental-sudo`):** RootFS modunda `newuidmap`/`newgidmap` ve `/etc/subuid`–`/etc/subgid` varsa gerçek Multi-UID (`uid=0` + `1..65535` eşlemesi, `chown`, `apt install`, `sudo -u`) etkinleşir; yazılabilir katman (`--experimental-writable`) ile birlikte host diskte subuid artığı bırakmayan bellek içi `--tmp-overlay` kullanılır. Araçlar, aralıklar veya AppArmor `userns` izni yoksa otomatik olarak güvenli tek-UID sarmalayıcısına düşer.
- **İzolasyon Sertleştirmesi:** Tüm modlarda koşulsuz `--cap-drop ALL`, tek-UID modunda `--unshare-all --unshare-user` (+ `NET=1` için `--share-net`) ve destekleyen Bubblewrap sürümlerinde `--disable-userns --assert-userns-disabled` eklendi. Seccomp BPF denylist'i genişletildi (`personality`, `pidfd_getfd`, `process_madvise`, `process_mrelease`, `kcmp`, saat/NUMA/hostname çağrıları) ve `socket()` adres aileleri `AF_UNIX`/`AF_INET`/`AF_INET6`/`AF_NETLINK` ile sınırlandırıldı.
- **Xephyr, Xauthority ve Pano Güvenliği:** Xephyr `-tst` ile başlatılır; konuk `Xauthority` dosyasından ana makine hostname'i kaldırıldı; metin pano köprüsünde (`TextClipboardBridge`) `guest_to_host` yönünde ANSI/OSC kaçış, NUL ve BiDi override karakterleri temizlenir ve `XAUTHORITY` sızıntısı / `xclip` süreç birikimi önlenir.
- **İsteğe Bağlı AppArmor Uyumluluk Taslağı:** Ubuntu 24.04+ `apparmor_restrict_unprivileged_userns=1` sistemleri için kaynak deposuna isteğe bağlı `debian/apparmor/safebox-core` profil taslağı ve CI sözdizimi doğrulaması eklendi.
- **RootFS Güvenlik Güncellemeleri ve CI/MSRV:** `scripts/build-rootfs.sh` içine Debian `${SUITE}-updates` ve `${SUITE}-security` (`signed-by`) depoları, `apt-get upgrade` adımı ile `/etc/safebox-rootfs-build.info` ve `/etc/safebox-rootfs-manifest.txt` üretimi eklendi; Rust `1.82` MSRV ve yayın CI doğrulamaları sıkılaştırıldı.

## English

- **Single Desktop (XFCE):** Streamlined the embedded RootFS and GUI desktop selection to **XFCE** only and removed Cinnamon 2D (legacy `cinnamon`/`cinnamon2d` values map to XFCE for backward compatibility).
- **Multi-UID User Namespaces with Safe Single-UID Fallback (`--experimental-sudo`):** Uses `newuidmap`/`newgidmap` and `/etc/subuid`–`/etc/subgid` in RootFS mode when available for real multi-UID `chown`, `apt install`, and `sudo -u`, paired with in-memory `--tmp-overlay` when `--experimental-writable` is enabled so no subuid-owned files remain on host disk; falls back cleanly to the single-UID wrapper when unavailable or blocked by AppArmor.
- **Isolation Hardening:** Added unconditional `--cap-drop ALL`, single-UID `--unshare-all --unshare-user` (with `--share-net` when `NET=1`), and `--disable-userns --assert-userns-disabled` when supported by `bwrap`. Expanded the Seccomp cBPF denylist (`personality`, `pidfd_getfd`, `process_madvise`, `process_mrelease`, `kcmp`, clock/NUMA/hostname syscalls) and restricted `socket()` domains to `AF_UNIX`, `AF_INET`, `AF_INET6`, and `AF_NETLINK`.
- **Xephyr, Xauthority & Clipboard Hardening:** Added `-tst` to Xephyr, removed the real host hostname from guest-readable `Xauthority`, and hardened `TextClipboardBridge` (`XAUTHORITY` env clearing, ANSI/OSC/NUL/BiDi sanitization on `guest_to_host`, and `xclip` writer process cleanup).
- **Optional AppArmor Compatibility Draft:** Added an optional source-repo `debian/apparmor/safebox-core` profile draft for Ubuntu 24.04+ `apparmor_restrict_unprivileged_userns=1` hosts with CI `apparmor_parser` validation.
- **RootFS Security Updates & CI/MSRV:** Updated `scripts/build-rootfs.sh` to enable Debian `${SUITE}-updates` and `${SUITE}-security` (`signed-by`), run `apt-get upgrade`, and emit `/etc/safebox-rootfs-build.info` and `/etc/safebox-rootfs-manifest.txt`; enforced Rust `1.82` MSRV and hardened release CI provenance checks.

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
