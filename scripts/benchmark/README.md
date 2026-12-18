# SafeBox Benchmark Suite (`scripts/benchmark/`)

SafeBox disk, RAM, CPU ve başlatma sürelerini kullanıcının mevcut `~/.config/safebox` yapılandırmasına ve çalışan kurulumuna zarar vermeden ölçen tekrarlanabilir Ubuntu 24.04 uyumlu betikler.

## Betikler

- **`bench_disk.sh`**:
  - `--rootfs /var/lib/safebox/rootfs`: Canlı RootFS toplam disk boyutu, paket sayısı, toplam `dpkg` Installed-Size, en büyük 25 paket, en büyük dizinler ve kalan `/var/cache/apt`, `/var/lib/apt/lists`, `/usr/share/doc`, `/usr/share/man`, `/usr/share/locale` boyutlarını raporlar.
  - `--simulate-noble`: Root yetkisi veya mevcut RootFS olmadan izole geçici dizinde gerçek Ubuntu 24.04 (`noble`) paket indeksleriyle eski baseline (`cinnamon-core` + `fonts-noto` + `tumbler`) ile `crates/safebox-setup/src/main.rs` içindeki güncel doğrudan Cinnamon listesini karşılaştırır.
- **`bench_ram.sh`**:
  - `--gui-idle`: İzole `HOME` / `XDG_RUNTIME_DIR` altında `xvfb-run` ile `safebox_gui.py` başlatıp RSS ve PSS değerlerini ölçer.
  - `--live-session [--scenario <ad>]`: Etkin `safebox-core` oturumu varsa `safebox-core`, `Xephyr`, cgroup `memory.current` / `memory.peak` ve `safebox-app.scope` altındaki süreçlerin (`cinnamon`, `muffin`, `nemo`, `epiphany`, `dbus-daemon` vb.) RSS/PSS dökümünü raporlar.
- **`bench_cpu.sh`**:
  - `--gui-idle --duration <sn>`: İzole GUI boşta CPU yüzdesini ölçer.
  - `--live-session --duration <sn> [--scenario <ad>]`: Etkin oturumda `safebox-core`, `Xephyr` ve sandbox cgroup `cpu.stat` (`usage_usec`) CPU yüzdesini ölçer.
- **`bench_startup.sh`**:
  - `safebox-core status --json` yanıt süresi (5 koşum medyanı), RootFS hazırlık durumu ve izole GUI açılış süresini ölçer.
  - `--launch-session --mode <host|rootfs> --desktop <ad>`: `/tmp/.X11-unix` yazılabilirse izole Xephyr + oturum açılış süresini ölçer; salt okunur konteyner/CI ortamlarında nedeni açıkça raporlar.
- **`run_all.sh`**:
  - Tüm ilgili ölçümleri `--out-dir` altında JSON çıktılarıyla toplar.

## Örnek Kullanım

```bash
# Ubuntu 24.04 apt bağımlılık simülasyonu + GUI ve başlatma ölçümleri
./scripts/benchmark/run_all.sh --simulate-noble

# Canlı RootFS disk ve aktif Cinnamon 2D oturum ölçümü (çalışan bir SafeBox oturumu açıkken)
./scripts/benchmark/bench_disk.sh --rootfs /var/lib/safebox/rootfs
./scripts/benchmark/bench_ram.sh --live-session --scenario cinnamon-idle
./scripts/benchmark/bench_cpu.sh --live-session --duration 10 --scenario cinnamon-idle
./scripts/benchmark/bench_startup.sh --launch-session --mode rootfs --desktop cinnamon
```
