# SafeBox Supply-Chain & Signed Update Security Guide

Bu belge SafeBox sürümlerinde dijital imza (`minisign` / Ed25519), CycloneDX SBOM (`safebox-sbom.cdx.json`) ve GitHub Build Provenance doğrulama süreçlerini açıklar.

## 1. Güvenlik Modeli (Fail-Closed)

SafeBox güncelleyicisi (`.deb` kurulumları için) şu katmanları uygular:

1. **Resmi kaynak kısıtı:** Yalnızca `https://github.com/winexee/safebox/releases/download/` önekiyle başlayan HTTPS adresleri kabul edilir; GitHub API yanıtı 512 KiB ile sınırlandırılır.
2. **SHA-256 bütünlük kontrolü:** `SHA256SUMS.txt` indirilir ve `.deb` paketi sabit zamanlı `hmac.compare_digest` ile doğrulanır.
3. **Ed25519 dijital imza (`minisign`):** `usr/share/safebox/safebox_gui.py` içinde güvenilen `SAFEBOX_RELEASE_PUBKEY` açık anahtarı yapılandırıldığında:
   - Sürümde `SHA256SUMS.txt.minisig` dosyası zorunlu tutulur.
   - `minisign` kurulu değilse, imza dosyası eksikse veya doğrulama başarısızsa kurulum **kesinlikle iptal edilir (fail-closed)**.
   - Açık anahtar henüz yapılandırılmamışsa arayüz bu durumu açıkça bildirir ve sahte "imza doğrulandı" mesajı göstermez.

## 2. Geliştirici Kurulumu: `minisign` Anahtar Çifti Üretme

Debian / Pardus / Ubuntu üzerinde:

```bash
sudo apt install minisign
minisign -G -p safebox-release.pub -s safebox-release.key
```

- `safebox-release.key` (gizli anahtar) **asla Git deposuna eklenmez**.
- `safebox-release.pub` dosyasının ikinci satırındaki `RW...` biçimindeki açık anahtar kopyalanır.

## 3. GitHub Actions Gizli Değişkenlerini (Secrets) Ekleme

Depo ayarlarında **Settings -> Secrets and variables -> Actions** altında aşağıdaki secret'ları tanımlayın:

- `MINISIGN_SECRET_KEY`: `safebox-release.key` dosyasının tam içeriği.
- `MINISIGN_SECRET_KEY_PASSWORD` (isteğe bağlı): Gizli anahtar parola korumalıysa parolası.

`MINISIGN_SECRET_KEY` tanımlı olduğunda `.github/workflows/release.yml` sürüm sırasında otomatik olarak `SHA256SUMS.txt.minisig` dosyasını üretir ve GitHub Release varlıklarına ekler. Ayrıca her sürümde `safebox-sbom.cdx.json` (CycloneDX 1.5 SBOM) ve `actions/attest-build-provenance` doğrulama kaydı üretilir.

## 4. Açık Anahtarı Depoya Gömme

`safebox-release.pub` içindeki `RW...` açık anahtarını `usr/share/safebox/safebox_gui.py` dosyasındaki `SAFEBOX_RELEASE_PUBKEY` sabitine yerleştirin:

```python
SAFEBOX_RELEASE_PUBKEY = "RW..."
```

Bu değişiklikten sonra SafeBox `Hakkında -> Sürüm ve Güncelleme` bölümünde **SHA-256 + Ed25519 (minisign)** durumunu gösterir ve imzasız veya bozuk imzalı `.deb` paketlerini reddeder.

## 5. Kullanıcılar İçin Elle Doğrulama Adımları

### A. `minisign` ile `SHA256SUMS.txt` İmzasını Doğrulama

```bash
minisign -V -P "<SAFEBOX_RELEASE_PUBKEY>" -m SHA256SUMS.txt -x SHA256SUMS.txt.minisig
```

### B. İndirilen Paketlerin SHA-256 Özetini Doğrulama

```bash
sha256sum -c SHA256SUMS.txt --ignore-missing
```

### C. GitHub Build Provenance (Attestation) Doğrulama

```bash
gh attestation verify safebox_latest_amd64.deb --repo winexee/safebox
```

### D. CycloneDX SBOM İnceleme

Her sürümde yayımlanan `safebox-sbom.cdx.json` dosyası paket bileşenlerini ve sürümlerini standart CycloneDX 1.5 JSON biçiminde içerir.
