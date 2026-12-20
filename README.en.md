# 🛡️ SafeBox - Ephemeral Container Desktop (Host Read-Only by default)

[![License: MIT](https://img.shields.io/badge/License-MIT-yellow.svg)](https://opensource.org/licenses/MIT)
[![Ubuntu](https://img.shields.io/badge/Ubuntu-24.04%20LTS-orange.svg)](https://ubuntu.com/)
[![Release](https://img.shields.io/badge/Release-v2.2.0-brightgreen.svg)](https://github.com/winexee/safebox/releases)
[![Rust](https://img.shields.io/badge/Rust-1.82+-black.svg)](https://www.rust-lang.org/)
[![Python](https://img.shields.io/badge/Python-3.8+-blue.svg)](https://www.python.org/)
[![Bash](https://img.shields.io/badge/Bash-5.0+-red.svg)](https://www.gnu.org/software/bash/)

🇹🇷 **[Türkçe Dokümantasyon (README.md)](README.md)** | 🏗️ **[Architecture & Developer Guide (docs/ARCHITECTURE.md)](docs/ARCHITECTURE.md)** | 🛡️ **[Security Policy (SECURITY.md)](SECURITY.md)**

SafeBox is a **Rust-powered**, **Bubblewrap**-based Linux **container (namespace)** desktop workspace designed to inspect untrusted files, browse in an ephemeral environment, and keep the host filesystem protected.

**v2.2.0:** Added an embedded, zero-Snap Debian Bookworm `rootfs.squashfs` image (dark-themed Cinnamon and XFCE, native `.deb` Firefox ESR, and lightweight daily apps) with instant `squashfuse`/`unsquashfs` runtime mounting; simplified desktop choices to Cinnamon and XFCE and refined the dark Openbox + `tint2` fallback in Instant Host mode.

> ⚠️ **WARNING - Isolation Boundaries:** SafeBox is **NOT** a Virtual Machine (VM). It shares the host Linux kernel and does not provide hardware virtualization. GPU device nodes (`/dev/dri`, `/dev/nvidia*`) and the host `:0` X11 display are not passed through. Host Read-Only mode mounts selected system paths read-only and uses disposable `/home/safebox`, `/tmp`, `/var`, and `/run` directories inside Xephyr (`-nolisten tcp`).

---

## ✨ Key Features & Polyglot Architecture

- **Rust Core Engine (`crates/safebox-core`):** Compiled native binary with zero external crate dependencies (`cargo build --offline --locked`), modularized across `config`, `mounts`, `seccomp`, `import_file`, `lifecycle`, `telemetry`, `mock`, and `sys` to manage CLI validation, `flock`, `0700` log/runtime directories (leaving parent `$XDG_RUNTIME_DIR` untouched), `0600` `O_NOFOLLOW` runtime artifacts, signal/cleanup RAII guards, `Xephyr`, classic BPF seccomp generation (`x86_64` / `aarch64`), `--exec-bwrap` FD bridging, and `status --json`.
- **Rust RootFS Installer (`crates/safebox-setup`):** Root-only `debootstrap` / `chroot` Cinnamon RootFS builder with per-component symlink checks, ownership/permission validation, exclusive `.safebox-setup.lock`, atomic `rootfs -> .old -> .tmp -> rootfs` upgrade keeping working RootFS intact on failure, validated `.old` rollback, reverse-order fail-closed submount unmount, and `SIGHUP`/`SIGINT`/`SIGTERM` cleanup.
- **Sandbox modes and desktops:** Instant Host Read-Only mode starts without a RootFS download; Isolated RootFS remains available as an advanced mode. Desktop selection supports Auto (Openbox, IceWM, XFCE, Cinnamon) and explicit sessions.
- **Namespace Isolation:** Separates User, PID, UTS, IPC, Cgroup (`--unshare-cgroup-try`), and optional Network namespaces via Bubblewrap (`bwrap`).
- **Seccomp BPF Filtering:** Denies high-risk syscalls (`unshare`, `setns`, `mount`, `bpf`, `userfaultfd`, `io_uring_*`, `kexec_load`, `keyctl`, `ptrace`, etc.) with `-EPERM`; filters namespace flags on `clone`, and returns `ENOSYS` for `clone3` so libc can fall back to the filtered `clone` syscall (`x86_64` and `aarch64`).
- **Fail-Closed Resource Limits:** Enforces Cgroup v2 `MemoryMax`, `CPUQuota`, and dynamic CPU affinity (`taskset`) through `systemd-run --user --scope` (`exit 107`).
- **Emergency Kill Switch:** `safebox-core stop` acquires an exclusive `safebox-stop.lock`, validates PID identity (`/proc/<pid>/stat` `starttime`, executable, `cmdline`, `safebox-app.scope`), and terminates the sandbox cleanly (`SIGTERM` -> `SIGKILL`).
- **Unresponsive Sandbox Watchdog:** Tracks engine (`15s`) and Xephyr desktop (`20s`) heartbeats separately with 2-strike GUI hysteresis and offers recovery without silent auto-kills.
- **One-Click Security Profiles:** Quickly apply session-only **Strict**, **Balanced**, or **Dev** settings (with live profile badge and explicit Seccomp-off warning; permissions are never persisted in `settings.json`).
- **Live Resource Monitor:** Displays cgroup v2 CPU% and memory usage in the interface with explicit `cgroup_error` diagnostics if cgroup v2 telemetry is unavailable.
- **File Import (`--import-file`):** Validates a single regular host file (`<= 256 MiB`, `16 MiB` free headroom, `O_NOFOLLOW | O_NONBLOCK`, `(dev, ino)` + bounded size/byte-count TOCTOU checks; symlinks/FIFOs rejected), stages via a `0600` temp file finalized to `0400` (`fchmod`) inside `0700` `runtime_dir`, and mounts it `--ro-bind` at `/home/safebox/Imported/<filename>`.
- **Python/GTK4 + Libadwaita Desktop & Bash Guest Init:** Modular bilingual UI (`safebox_gui.py`, `safebox_gui_state.py`, `safebox_diagnostics.py`) with Dark/Light/System themes and non-blocking telemetry polling, paired with a `shellcheck`-clean Bash guest entrypoint (`guest-init`).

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

- **Download:** [`safebox_2.2.0-1_amd64.deb`](https://github.com/winexee/safebox/releases/download/v2.2.0/safebox_2.2.0-1_amd64.deb) · [`SHA256SUMS`](https://github.com/winexee/safebox/releases/download/v2.2.0/SHA256SUMS) · [All releases (`v2.2.0`)](https://github.com/winexee/safebox/releases/tag/v2.2.0)

```bash
# (Optional) Verify SHA-256 integrity of the downloaded package:
sha256sum -c SHA256SUMS

# Install (automatically resolves required system dependencies):
sudo apt install ./safebox_2.2.0-1_amd64.deb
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

- **Minimal direct Cinnamon 2D package set:** Replaces the `cinnamon-core` metapackage with explicit Cinnamon components (`cinnamon`, `cinnamon-session`, `cinnamon-control-center`, `cinnamon-settings-daemon`, `cinnamon-screensaver`, `muffin`, `cinnamon-l10n`, `dconf-gsettings-backend`, `librsvg2-common`). Preserves Nemo, GNOME Terminal, GNOME System Monitor, Gedit, Epiphany, `Yaru`/`Adwaita`/`DMZ-White` themes, and Turkish (`tr_TR.UTF-8`, `C.UTF-8`) localization while excluding Xephyr-unused `lightdm`, `xserver-xorg*`, `desktop-base`, and `plymouth`.
- **Font and thumbnailer cleanup:** Replaces `fonts-noto` with `fonts-dejavu-core` alongside `fonts-liberation`, and removes XFCE's `tumbler` (Nemo uses its own thumbnailer).
- **`dpkg` `path-exclude` & `apt` tuning:** Writes `/etc/dpkg/dpkg.cfg.d/01-safebox-nodoc` before Stage 2 installs (preserving `tr*`, `en*`, `C*`, `locale.alias`, `/usr/share/doc/*/copyright`, and `/usr/share/i18n`), narrows Stage 1 `debootstrap` to `--components=main`, and passes `-o Acquire::Languages=none` to `apt-get update`.
- **Recorded real & simulation measurements:**
  - *Real Ubuntu 24.04.5 LTS VM comparison (`d01983e` vs working tree, `1280x800`, `6s`, `net=0`, `scripts/benchmark/compare_versions.py`)*: RootFS `1262.37 -> 1249.29 MiB` (`-13.08 MiB`, `678 -> 715` packages; `706` `copyright` files preserved vs `0` in `d01983e`), GUI idle `141.07 -> 141.58 MiB` (`0.333% -> 0.000%` CPU), Cinnamon idle `cg 317.05 -> 331.41 MiB` (`PSS 443.68 -> 457.34 MiB`, `0.81% -> 0.86%` CPU), healthy session ready `165.2 -> 112.0 ms`.
  - *Real Ubuntu 22.04 (`jammy`) RootFS build & live Cinnamon 5.2 2D test (inside Ubuntu 24.04 VM)*: `1304.10 MiB` allocated (`1180.91 MiB` apparent, `691` packages, `682` `copyright` files preserved, `dpkg --audit` clean); Cinnamon 5.2.7, Nemo 5.2.4, GNOME Terminal 3.44.0, Gedit 41.0, GNOME System Monitor 42.0, and Epiphany 42.4 verified live.
  - *APT metadata simulations (NOT live disk size)*: `noble` (`bench_disk.sh --simulate-noble`): `698 -> 662` pkgs (`-36`), `1217.36 -> 1150.12 MiB` `Installed-Size` (`-67.24 MiB`, `-21.78 MiB` download); `jammy` (`--simulate-jammy`): `681 -> 641` pkgs (`-40`), `1290.28 -> 1254.32 MiB` `Installed-Size` (`-35.97 MiB`, `-11.81 MiB` download).
  - *Open finding:* During real `debootstrap` builds (unlike host `apt-get -s` simulations), `network-manager-gnome`'s `gnome-shell | policykit-1-gnome | polkit-1-auth-agent` OR dependency pulled `gnome-shell` on both `noble` and `jammy`, limiting net disk savings. See [`scripts/benchmark/README.md`](scripts/benchmark/README.md) to reproduce all 8 scenarios.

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
shellcheck --severity=style usr/bin/safebox usr/share/safebox/guest-init usr/share/safebox/safebox-guest-blocker packaging/arch/update-checksum.sh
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

---

## 📞 License

Released under the **MIT License**. Author: Mehmet Akif Şahin ([winexee](https://github.com/winexee/safebox)).
