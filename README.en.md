# 🛡️ SafeBox - Ephemeral Container Desktop (Host Read-Only by default)

[![License: MIT](https://img.shields.io/badge/License-MIT-yellow.svg)](https://opensource.org/licenses/MIT)
[![Ubuntu](https://img.shields.io/badge/Ubuntu-24.04%20LTS-orange.svg)](https://ubuntu.com/)
[![Release](https://img.shields.io/badge/Release-v2.2.0-brightgreen.svg)](https://github.com/winexee/safebox/releases)
[![Rust](https://img.shields.io/badge/Rust-1.82+-black.svg)](https://www.rust-lang.org/)
[![Python](https://img.shields.io/badge/Python-3.8+-blue.svg)](https://www.python.org/)
[![Bash](https://img.shields.io/badge/Bash-5.0+-red.svg)](https://www.gnu.org/software/bash/)

🇹🇷 **[Türkçe Dokümantasyon (README.md)](README.md)** | 🏗️ **[Architecture & Developer Guide (docs/ARCHITECTURE.md)](docs/ARCHITECTURE.md)** | 🛡️ **[Security Policy (SECURITY.md)](SECURITY.md)**

SafeBox is a **Rust-powered**, **Bubblewrap**-based Linux **container (namespace)** desktop workspace designed to inspect untrusted files, browse in an ephemeral environment, and keep the host filesystem protected.

**v2.2.0:** Added an embedded, zero-Snap Debian Bookworm `rootfs.squashfs` image (dark-themed, lightweight XFCE 4.18, native `.deb` Firefox ESR, and lightweight daily apps) with instant `squashfuse`/`unsquashfs` runtime mounting; streamlined the RootFS desktop to **XFCE** and refined the dark Openbox + `tint2` fallback in Instant Host mode.

> ⚠️ **WARNING - Isolation Boundaries:** SafeBox is **NOT** a Virtual Machine (VM). It shares the host Linux kernel and does not provide hardware virtualization. GPU device nodes (`/dev/dri`, `/dev/nvidia*`) and the host `:0` X11 display are not passed through. Host Read-Only mode mounts selected system paths read-only and uses disposable `/home/safebox`, `/tmp`, `/var`, and `/run` directories inside Xephyr (`-nolisten tcp`).

---

## ✨ Key Features & Polyglot Architecture

- **Rust Core Engine (`crates/safebox-core`):** Compiled native binary with zero external crate dependencies (`cargo build --offline --locked`), modularized across `config`, `mounts`, `seccomp`, `import_file`, `lifecycle`, `telemetry`, `mock`, and `sys` to manage CLI validation, `flock`, `0700` log/runtime directories (leaving parent `$XDG_RUNTIME_DIR` untouched), `0600` `O_NOFOLLOW` runtime artifacts, signal/cleanup RAII guards, `Xephyr`, classic BPF seccomp generation (`x86_64` / `aarch64`), `--exec-bwrap` FD bridging, and `status --json`.
- **Rust RootFS Installer (`crates/safebox-setup`):** Root-only `debootstrap` / `chroot` XFCE RootFS builder with per-component symlink checks, ownership/permission validation, exclusive `.safebox-setup.lock`, atomic `rootfs -> .old -> .tmp -> rootfs` upgrade keeping working RootFS intact on failure, validated `.old` rollback, reverse-order fail-closed submount unmount, and `SIGHUP`/`SIGINT`/`SIGTERM` cleanup.
- **Sandbox modes and desktops:** When the bundled `rootfs.squashfs` is present, the GUI defaults to **Isolated RootFS** (otherwise Instant Host Read-Only). The RootFS desktop is streamlined to dark-themed, lightweight **XFCE**, falling back to themed Openbox + `tint2` + `xterm` in Instant Host mode if XFCE is unavailable. The CLI (`--desktop`) continues to accept legacy `auto`/`openbox`/`icewm`/`cinnamon` values for compatibility (`cinnamon` -> `xfce`).
- **Namespace Isolation:** Separates User, PID, UTS, IPC, Cgroup (`--unshare-cgroup-try`), and optional Network namespaces via Bubblewrap (`bwrap`).
- **Seccomp BPF Filtering:** Denies high-risk syscalls (`unshare`, `setns`, `mount`, `bpf`, `userfaultfd`, `io_uring_*`, `kexec_load`, `keyctl`, `ptrace`, etc.) with `-EPERM`; filters namespace flags on `clone`, returns `ENOSYS` for `clone3`, and uses `SECCOMP_RET_KILL_PROCESS` on architecture mismatch (`x86_64` and `aarch64`).
- **Fail-Closed Resource Limits:** Enforces Cgroup v2 `MemoryMax`, `MemorySwapMax=0`, `TasksMax=1536`, `CPUQuota`, and dynamic CPU affinity (`taskset`) through `systemd-run --user --scope` (`exit 107`).
- **Per-Session Xephyr Authentication:** Generates a fresh `0600` `Xauthority` (`MIT-MAGIC-COOKIE-1`) inside `0700` `runtime_dir`, starts `Xephyr -auth`, probes via `xlsclients` using that file, mounts it `--ro-bind` at `/run/user/1000/Xauthority`, and deletes it on shutdown.
- **Emergency Kill Switch:** `safebox-core stop` acquires an exclusive `safebox-stop.lock`, validates PID identity (`/proc/<pid>/stat` `starttime`, executable, `cmdline`, `safebox-app.scope`), and terminates the sandbox cleanly (`SIGTERM` -> `SIGKILL`).
- **Unresponsive Sandbox Watchdog:** Tracks engine (`15s`) and Xephyr desktop (`20s`) heartbeats separately with 2-strike GUI hysteresis and offers recovery without silent auto-kills.
- **One-Click Security Profiles:** Quickly apply session-only **Strict**, **Balanced**, or **Dev** settings (with live profile badge and explicit Seccomp-off warning; permissions are never persisted in `settings.json`).
- **Live Resource Monitor:** Displays cgroup v2 CPU% and memory usage in the interface with explicit `cgroup_error` diagnostics if cgroup v2 telemetry is unavailable.
- **File Import (`--import-file`):** Validates a single regular host file (`<= 256 MiB`, `16 MiB` free headroom, `O_NOFOLLOW | O_NONBLOCK`, `(dev, ino)` + bounded size/byte-count TOCTOU checks; symlinks/FIFOs rejected), stages via a `0600` temp file finalized to `0400` (`fchmod`) inside `0700` `runtime_dir`, and mounts it `--ro-bind` at `/home/safebox/Imported/<filename>`.
- **Python/GTK4 + Libadwaita Desktop & Bash Guest Init:** Modular bilingual UI (`safebox_gui.py`, `safebox_gui_state.py`, `safebox_diagnostics.py`) with Dark/Light/System themes and non-blocking telemetry polling, paired with a `shellcheck`-clean Bash guest entrypoint (`guest-init`).

### 📦 Default RootFS Applications
- **Embedded Debian Bookworm `rootfs.squashfs` (default, zero-Snap, `fuse3`/`squashfuse`):** native `.deb` **Firefox ESR**, **XFCE 4.18** (bottom panel, Whisker Menu, `Arc-Dark`/`Papirus-Dark`), **XFCE Terminal**, **Thunar**, **Mousepad**, **XFCE Task Manager**, Ristretto, Xarchiver, qpdfview, and Galculator.
- **Optional Ubuntu RootFS (`safebox-setup`):** XFCE 4, Thunar, XFCE Terminal, Mousepad, XFCE Task Manager, and Epiphany.

---

## 📋 Supported Platforms & Architectures

| Target | Status | Notes |
|--------|--------|-------|
| **Ubuntu 24.04 LTS+** | Full Support | Full runtime, cgroup v2, and GTK4/Libadwaita (`Adw >= 1.4`) GUI. Building from source requires Rust `1.82+` (use `rustup` where apt `rustc <= 1.75`). |
| **Ubuntu 22.04 LTS** | Core / CLI | `safebox-core`, `safebox-setup`, `bwrap`, and Seccomp work cleanly; native apt `gir1.2-adw-1` (`1.1.7`) is below `SafeBoxGUI`'s `>= 1.4` API requirement (`NavigationSplitView`, `ToolbarView`, `SpinRow`, `SwitchRow`, `Breakpoint`). |
| **Debian 13 (Trixie)+** | Full Support | Native `rustc 1.85.1` (`>= 1.82` MSRV) and `gir1.2-adw-1 1.7.6` (`>= 1.4`) support full source builds and GUI. Debian 12 (Bookworm) ships `rustc 1.63` and `Adw 1.2.2` and is not natively compatible. |
| **Arch Linux (`x86_64`)** | Supported | Official `[core]` / `[extra]` packages (`debootstrap` is in official `[extra]`; requires `librsvg` and `python-cairo`). See [`packaging/arch/PKGBUILD`](packaging/arch/PKGBUILD). |
| **ARM64 (`aarch64`)** | Static Cross-Compile Only | `safebox-core` (including `aarch64` seccomp cBPF in `seccomp.rs`) and `safebox-setup` pass `aarch64-unknown-linux-gnu` CI `clippy` and release cross-builds; **live ARM64 runtime has not been tested on hardware**. |

---

## 🚀 Build & Installation

### Install via Prebuilt `.deb` Package (Recommended)

Download the prebuilt `.deb` package directly for Ubuntu 24.04+ / Debian 13 (Trixie)+ (`amd64`):

- **Download:** [Latest `.deb` package](https://github.com/winexee/safebox/releases/latest/download/safebox_latest_amd64.deb) · [`SHA256SUMS`](https://github.com/winexee/safebox/releases/latest/download/SHA256SUMS) · [All releases](https://github.com/winexee/safebox/releases/latest)

```bash
# (Optional) Verify SHA-256 integrity of the downloaded package:
sha256sum -c SHA256SUMS

# Install (automatically resolves required system dependencies):
sudo apt install ./safebox_latest_amd64.deb
```

### 1. Install Dependencies & Rust Toolchain (MSRV: Rust 1.82+)

On Ubuntu 24.04+ / Debian 13 (Trixie)+:

```bash
sudo apt update
sudo apt install build-essential bubblewrap xserver-xephyr x11-utils dbus-x11 dbus-daemon openbox pkexec python3 python3-gi python3-gi-cairo gir1.2-gtk-4.0 gir1.2-adw-1 librsvg2-common adwaita-icon-theme gsettings-desktop-schemas
```

*(Optional: Install `debootstrap` only if you want Isolated RootFS mode: `sudo apt install debootstrap`. In the `.deb` package, `debootstrap` is listed under `Suggests` and `safebox-setup` installs it automatically when missing.)*

> **Rust 1.82+ Note:** Debian 13 (`trixie`)+ provides `rustc >= 1.85` via apt. On Ubuntu 22.04/24.04 (where apt `rustc` is `<= 1.75`), install the stable toolchain via [rustup](https://rustup.rs/) before building from source.

### 2. Build & Install from Source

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

### 3. Optional: Build the Isolated Guest RootFS

Instant Host Read-Only mode is the default and does not download a RootFS. To use Isolated RootFS mode, install it with the GUI's **Install RootFS** button or run:

```bash
sudo safebox-setup
```

*(For non-interactive setup, run `sudo safebox-setup --yes`. `--distro` accepts only `noble` and `jammy`.)*

### RootFS Optimization & Benchmark Suite

- **Minimal direct XFCE package set:** Installs explicit XFCE components (`xfce4-session`, `xfce4-panel`, `xfwm4`, `xfdesktop4`, `xfce4-settings`, `xfce4-whiskermenu-plugin`, `thunar`, `xfce4-terminal`, `mousepad`, `xfce4-taskmanager`) instead of the `xfce4` metapackage. Preserves `Arc-Dark`/`Papirus-Dark`/`DMZ-White` themes and Turkish (`tr_TR.UTF-8`, `C.UTF-8`) localization while excluding Xephyr-unused `lightdm`, `xserver-xorg*`, `desktop-base`, `plymouth`, and `gnome-shell`.
- **Font and compositor tuning:** Uses `fonts-liberation` + `fonts-dejavu-core` and disables `xfwm4` compositing (`use_compositing = false`) and shadows for low RAM/CPU overhead inside Xephyr.
- **`dpkg` `path-exclude` & `apt` tuning:** Writes `/etc/dpkg/dpkg.cfg.d/01-safebox-nodoc` before Stage 2 installs (preserving `tr*`, `en*`, `C*`, `locale.alias`, `/usr/share/doc/*/copyright`, and `/usr/share/i18n`), narrows Stage 1 `debootstrap` to `--components=main`, and passes `-o Acquire::Languages=none` to `apt-get update`.
- **Historical benchmark note:** See [`scripts/benchmark/README.md`](scripts/benchmark/README.md) for the reproducible 8-scenario suite and prior v2.1.x baseline notes.

---

## 💻 Usage & Automated Tests

Launch the GTK4 + Libadwaita desktop:

```bash
safebox
```

Network access, audio sockets, and the shared host folder are disabled by default (and writable sharing is always disabled in Instant Host Read-Only mode). Enable only the access needed for a session.

Run Rust, ShellCheck, and Python verification suites locally:

```bash
cargo fmt --check
cargo clippy --workspace --all-targets -- -D warnings
SAFEBOX_REQUIRE_SECCOMP_BWRAP=1 cargo test --workspace --offline --locked
cargo build --release --offline --locked --workspace
shellcheck --severity=style usr/bin/safebox usr/share/safebox/guest-init usr/share/safebox/safebox-guest-blocker scripts/build-rootfs.sh packaging/arch/update-checksum.sh
shellcheck -s bash -e SC2034,SC2154,SC2164 packaging/arch/PKGBUILD
python3 -m py_compile usr/share/safebox/safebox_gui.py usr/share/safebox/safebox_gui_state.py usr/share/safebox/safebox_diagnostics.py tests/test_safebox.py tests/test_sandbox_integration.py tests/check_version_consistency.py tests/gui_smoke.py
python3 tests/check_version_consistency.py --tag v2.2.0
env -u DISPLAY -u WAYLAND_DISPLAY python3 -m unittest discover -s tests -v
NO_AT_BRIDGE=1 GSK_RENDERER=cairo xvfb-run -a -s "-screen 0 1280x800x24" dbus-run-session -- python3 tests/gui_smoke.py
```

For full security guarantees, threat model details, and vulnerability reporting, see [`SECURITY.md`](SECURITY.md).

---

## 🛡️ Security Threat Model & Trade-offs

- **Shared Kernel:** Kernel exploits bypass container boundaries.
- **Seccomp Denylist:** Blocks dangerous kernel/namespace/debug syscalls by default while keeping desktop apps working; it does not replace VM isolation.
- **X11 / Xephyr:** Host `:0` X11 socket is not bound into the container; only the isolated Xephyr (`-nolisten tcp`) socket is mounted.
- **Audio Sockets:** When enabled (`Audio=1`), host PulseAudio or PipeWire sockets are bind-mounted, exposing host audio/microphone access surface.
- **Logs & Runtime Artifacts:** Guest session changes vanish on exit. Host `log_dir` (`~/.local/share/safebox`, `0700`), `safebox-engine.log` (`0600`, `O_NOFOLLOW`), `runtime_dir` (`$XDG_RUNTIME_DIR/safebox`, `0700`, leaving `$XDG_RUNTIME_DIR` parent untouched), and runtime files (`0600`) enforce UID/symlink checks; `--import-file` stages via `0600` temp -> `0400` final read-only bind.
- **Snap Confinement:** Uses `confinement: classic` intentionally so Bubblewrap, `systemd-run`, and `pkexec` can manage namespaces and `/var/lib/safebox/rootfs`.
- **Experimental Writable System Layer (OverlayFS — OFF by default):** Available only in `Isolated RootFS` mode (`--experimental-writable` or Settings → Experimental Features) and rejected fail-closed in `host` mode or when `bwrap` lacks `--overlay` support. Mounts a temporary on-disk `0700` OverlayFS (`upper`/`work`) over the read-only RootFS with minimal capabilities (`CAP_DAC_OVERRIDE`, `CAP_FOWNER`, `CAP_CHOWN`), allowing ephemeral session-only writes to system paths such as `/etc`, `/usr`, and `/var` while keeping `no_new_privs` intact and discarding all changes on exit. Known limits: the host kernel is still shared (use a full VM such as QEMU/KVM for malware analysis), the desktop session remains `uid=1000` for D-Bus/Firefox compatibility (so `dpkg`/`apt install` still requires `euid=0`), unprivileged single-UID user namespaces reject multi-UID `chown` (e.g. `chown 100:100` returns `EINVAL`), and `snap` packages are unsupported inside the sandbox.

---

## 📞 License

Released under the **MIT License**. Author: Mehmet Akif Şahin ([winexee](https://github.com/winexee/safebox)).
