# 🛡️ SafeBox - Ephemeral Container Desktop (Host Read-Only by default)

[![License: MIT](https://img.shields.io/badge/License-MIT-yellow.svg)](https://opensource.org/licenses/MIT)
[![Ubuntu](https://img.shields.io/badge/Ubuntu-24.04%20LTS-orange.svg)](https://ubuntu.com/)
[![Release](https://img.shields.io/badge/Release-v2.1.1-brightgreen.svg)](https://github.com/winexee/safebox/releases)
[![Rust](https://img.shields.io/badge/Rust-1.82+-black.svg)](https://www.rust-lang.org/)
[![Python](https://img.shields.io/badge/Python-3.8+-blue.svg)](https://www.python.org/)
[![Bash](https://img.shields.io/badge/Bash-5.0+-red.svg)](https://www.gnu.org/software/bash/)

🇹🇷 **[Türkçe Dokümantasyon (README.md)](README.md)** | 🏗️ **[Architecture & Developer Guide (docs/ARCHITECTURE.md)](docs/ARCHITECTURE.md)** | 🛡️ **[Security Policy (SECURITY.md)](SECURITY.md)**

SafeBox is a **Rust-powered**, **Bubblewrap**-based Linux **container (namespace)** desktop workspace designed to inspect untrusted files, browse in an ephemeral environment, and keep the host filesystem protected.

**v2.1.1:** Hardened Emergency Kill Switch / watchdog / `--import-file` / seccomp checks, modularized Rust core & GUI diagnostics, explicit cgroup v2 error telemetry, and `SECURITY.md`.

> ⚠️ **WARNING - Isolation Boundaries:** SafeBox is **NOT** a Virtual Machine (VM). It shares the host Linux kernel and does not provide hardware virtualization. GPU device nodes (`/dev/dri`, NVIDIA) and the host X11 display are not passed through. Host Read-Only mode mounts selected system paths read-only and uses disposable home, `/tmp`, `/var`, and `/run` directories inside Xephyr (`-nolisten tcp`).

---

## ✨ Key Features & Polyglot Architecture

- **Rust Core Engine (`crates/safebox-core`):** Compiled native binary with zero external crate dependencies (`cargo build --offline --locked`), modularized across `config`, `mounts`, `seccomp`, `import_file`, `lifecycle`, and `telemetry` to manage CLI validation, `flock`, signal/cleanup RAII guards, `Xephyr`, classic BPF seccomp generation (`x86_64` / `aarch64`), `--exec-bwrap` FD bridging, and `status --json`.
- **Rust RootFS Installer (`crates/safebox-setup`):** Root-only `debootstrap` / `chroot` Cinnamon RootFS builder with critical path/unmarked-directory safety checks, RAII `Drop` mount cleanup, and `.old` backup rollback on failure.
- **Sandbox modes and desktops:** Instant Host Read-Only mode starts without a RootFS download; Isolated RootFS remains available as an advanced mode. Desktop selection supports Auto (Openbox, IceWM, XFCE, Cinnamon) and explicit sessions.
- **Namespace Isolation:** Separates User, PID, UTS, IPC, Cgroup (`--unshare-cgroup-try`), and optional Network namespaces via Bubblewrap (`bwrap`).
- **Seccomp BPF Filtering:** Denies high-risk syscalls (`unshare`, `setns`, `mount`, `bpf`, `userfaultfd`, `io_uring_*`, `kexec_load`, `keyctl`, `ptrace`, etc.) with `-EPERM`; filters namespace flags on `clone`, and returns `ENOSYS` for `clone3` so libc can fall back to the filtered `clone` syscall.
- **Fail-Closed Resource Limits:** Enforces Cgroup v2 `MemoryMax`, `CPUQuota`, and dynamic CPU affinity (`taskset`) through `systemd-run --user --scope`.
- **Emergency Kill Switch:** `safebox-core stop` acquires an exclusive lock, validates PID identity (`/proc/<pid>/stat` starttime/exe/scope), and terminates the sandbox cleanly (`SIGTERM` -> `SIGKILL`).
- **Unresponsive Sandbox Watchdog:** Tracks engine and Xephyr desktop heartbeats separately with 2-strike GUI hysteresis and offers recovery without silent auto-kills.
- **One-Click Security Profiles:** Quickly apply session-only **Strict**, **Balanced**, or **Dev** settings (with live profile badge and explicit Seccomp-off warning).
- **Live Resource Monitor:** Displays cgroup v2 CPU% and memory usage in the interface with explicit `cgroup_error` diagnostics if cgroup v2 telemetry is unavailable.
- **File Import (`--import-file`):** Stages a single regular file (up to `256 MiB`) privately (`0600`) and mounts it read-only inside SafeBox (`/home/safebox/Imported/<filename>`).
- **Python/GTK4 + Libadwaita Desktop & Bash Guest Init:** Modular bilingual UI (`safebox_gui.py`, `safebox_gui_state.py`, `safebox_diagnostics.py`) with Dark/Light/System themes and non-blocking telemetry polling, paired with a `shellcheck`-clean Bash guest entrypoint (`guest-init`).

---

## 🚀 Build & Installation

### 1. Install Dependencies & Rust Toolchain

```bash
sudo apt update
sudo apt install build-essential cargo rustc bubblewrap xserver-xephyr dbus-x11 python3 python3-gi gir1.2-gtk-4.0 gir1.2-adw-1 librsvg2-common debootstrap pkexec openbox x11-utils
```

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

---

## 💻 Usage & Automated Tests

Launch the GTK4 + Libadwaita desktop:

```bash
safebox
```

Network access, audio sockets, and the shared host folder are disabled by default. Enable only the access needed for a session.

Run Rust, ShellCheck, and Python verification suites locally:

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

For full security guarantees, threat model details, and vulnerability reporting, see [`SECURITY.md`](SECURITY.md).

---

## 🛡️ Security Threat Model & Trade-offs

- **Shared Kernel:** Kernel exploits bypass container boundaries.
- **Seccomp Denylist:** Blocks dangerous kernel/namespace/debug syscalls by default while keeping desktop apps working; it does not replace VM isolation.
- **X11 / Xephyr:** Host `:0` X11 socket is not bound into the container; only the isolated Xephyr (`-nolisten tcp`) socket is mounted.
- **Audio Sockets:** When enabled (`Audio=1`), host PulseAudio or PipeWire sockets are bind-mounted, exposing host audio/microphone access surface.
- **Snap Confinement:** Uses `confinement: classic` intentionally so Bubblewrap, `systemd-run`, and `pkexec` can manage namespaces and `/var/lib/safebox/rootfs`.

---

## 📞 License

Released under the **MIT License**. Author: Mehmet Akif Şahin ([winexee](https://github.com/winexee/safebox)).
