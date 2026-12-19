# SafeBox Benchmark Suite (`scripts/benchmark/`)

SafeBox disk, RAM, CPU, başlatma/kapatma ve sürüm karşılaştırma ölçümlerini kullanıcının mevcut `~/.config/safebox` yapılandırmasına, RootFS kurulumuna veya açık oturumuna dokunmadan yürüten tekrarlanabilir Ubuntu 22.04 / 24.04 uyumlu araçlar.

## Betikler

- **`bench_common.py`**: İzole ortam oluşturma, aktif oturum koruması, `/proc` RSS/PSS/CPU okuma, boş X ekranı seçimi, cgroup/süreç örnekleme ve `/home/<kullanıcı>` kişisel yol maskeleme (`<HOME>`, `<REPO>`, `<TMP_BENCH>`).
- **`bench_session.py`**: İzole `HOME`/`XDG_*` ve dinamik `Xvfb` altında SafeBox oturumunu kendisi başlatıp 8 senaryoyu ölçer ve sonunda tüm süreçleri temizler:
  1. `gui_idle` (GUI boşta + açılış süresi + adaptif polling 10s/2s doğrulaması)
  2. `cinnamon_boot` (Cinnamon yeni açılmış + Xephyr/sağlıklı oturum/Cinnamon hazır süreleri + 2s motor heartbeat kontrolü)
  3. `cinnamon_idle` (Cinnamon boşta)
  4. `nemo_open` (Nemo açık)
  5. `epiphany_open` (Epiphany açık)
  6. `terminal_open` (GNOME Terminal açık)
  7. `multi_app` (Birden fazla uygulama açık: Nemo, Terminal, Gedit, System Monitor, Epiphany)
  8. `shutdown` (SafeBox kapatılırken süre, `memory.peak` ve artık süreç sayısı)
  - Ölçülemeyen senaryo/metrikler **asla `0` yazılmaz**; `measured: false` + `reason` veya `null` / `Ölçülmedi` olarak raporlanır.
- **`bench_disk.sh`**:
  - `--rootfs <PATH>`: Canlı RootFS disk boyutu (`allocated` + `apparent`), paket sayısı, `dpkg` Installed-Size, en büyük 25 paket, dizinler ve kalan `/var/cache/apt`, `/var/lib/apt/lists`, `/usr/share/doc` (`copyright` sayısı), `/usr/share/man`, `/usr/share/locale`, `/usr/share/locale-langpack` boyutlarını raporlar.
  - `--simulate-noble` / `--simulate-jammy` / `--simulate-distro <noble|jammy>`: Root yetkisi olmadan izole APT indeksleriyle bağımlılık simülasyonu yapar (canlı diskten ayrı tutulur).
- **`bench_ram.sh` / `bench_cpu.sh` / `bench_startup.sh`**: Tekil ölçüm betikleri (`--core-bin`, `--gui-script`, `--share-dir` destekli; kişisel yolları JSON içinde maskeler).
- **`compare_versions.py`**: Önceki ve yeni sürüm `summary.json` çıktılarını (veya `--old-ref <git-ref>` ile izole derleme/koşumu) aynı koşullarda karşılaştırır; maskelenmiş `comparison.json` ve `comparison.md` (RootFS boyutu, Paket sayısı, Boşta RAM, Cinnamon RAM, Boşta CPU, Açılış süresi + 8 senaryo tablosu) üretir.
- **`run_all.sh`**: `bench_disk.sh` + `bench_startup.sh` + `bench_session.py` çalıştırıp `summary.json` (ve istenirse otomatik `comparison.json`/`comparison.md`) üretir.

## Örnek Kullanım

```bash
# 8 senaryolu izole tam benchmark (açık kullanıcı oturumuna dokunmaz)
./scripts/benchmark/run_all.sh \
  --rootfs /var/lib/safebox/rootfs \
  --resolution 1280x800 \
  --duration 6 \
  --out-dir /tmp/safebox-bench-new

# Önceki ve yeni sürüm karşılaştırması (JSON + Markdown)
python3 ./scripts/benchmark/compare_versions.py \
  --old-dir /tmp/safebox-bench-old \
  --new-dir /tmp/safebox-bench-new \
  --old-label "Önceki sürüm" \
  --new-label "Yeni sürüm" \
  --json-out /tmp/safebox-bench-new/comparison.json \
  --md-out /tmp/safebox-bench-new/comparison.md

# Veya tek komutla önceki git commit ile otomatik derleme ve karşılaştırma
./scripts/benchmark/run_all.sh \
  --compare-old-ref d01983e \
  --old-rootfs /var/lib/safebox/rootfs-old
```
