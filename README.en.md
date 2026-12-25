# 🛡️ SafeBox — Ephemeral, Isolated Linux Desktop

[![License: MIT](https://img.shields.io/badge/License-MIT-yellow.svg)](https://opensource.org/licenses/MIT)
[![Ubuntu](https://img.shields.io/badge/Ubuntu-24.04%20LTS-orange.svg)](https://ubuntu.com/)
[![Release](https://img.shields.io/badge/Release-v2.6.0-brightgreen.svg)](https://github.com/winexee/safebox/releases)
[![Rust](https://img.shields.io/badge/Rust-1.82+-black.svg)](https://www.rust-lang.org/)
[![Python](https://img.shields.io/badge/Python-3.8+-blue.svg)](https://www.python.org/)
[![Bash](https://img.shields.io/badge/Bash-5.0+-red.svg)](https://www.gnu.org/software/bash/)
[![safebox](https://snapcraft.io/safebox/badge.svg)](https://snapcraft.io/safebox)

🌐 **[Türkçe dokümantasyon (README.md)](README.md)** · 🏗️ **[Architecture and developer guide](docs/ARCHITECTURE.md)** · 🛡️ **[Security policy](SECURITY.md)**

SafeBox is a **Rust** and **Bubblewrap**-based Linux namespace sandbox that provides a separate desktop session. It helps protect host files, but it is not a virtual machine (VM) and shares the host's Linux kernel.

**v2.6.0:** Adds a real `fuse-overlayfs` fallback engine for older `bwrap` releases (Debian 12 / Pardus 23), simplifies Turkish and English security toggle copy, fixes the `SafeBox` app name and window icon, and ships verified multi-distro packages for Debian 12, Pardus 23, Debian 13, Ubuntu 24.04+, and Arch Linux. All layered security controls (Watchdog event log, configurable `pids.max` / `MemorySwapMax=0`, `RLIMIT_CORE=0`, `--strict-seccomp`, `--identity-mask`, clipboard size selector, `--quarantine-export`, `--landlock`, and `--non-dumpable`) remain enabled. The published packages bundle the XFCE `rootfs.squashfs` image; `Host Read-Only` runs only when explicitly selected.

> ⚠️ **Isolation boundary:** SafeBox does not provide hardware virtualization. Guest applications share the host kernel. Network, audio, and writable sharing are separate permissions; read the limitations below, especially before inspecting suspicious software.

## ✨ Features

### One desktop: XFCE

- **XFCE** is the only default desktop in the embedded RootFS; Cinnamon 2D has been removed.
- Legacy `cinnamon` and `cinnamon2d` values in old settings or `--desktop`/`SAFEBOX_DESKTOP` inputs are mapped to XFCE for compatibility.
- In Host Read-Only mode, if XFCE is not installed on the host, SafeBox falls back to **Openbox + `tint2`**. Before launch, the interface warns that host applications (`/usr/share/applications`) will be visible read-only.

### XFCE appearance and desktop applications

- Embedded XFCE uses the `Arc-Dark` theme, `Papirus-Dark` icons, the `DMZ-White` cursor, and the `Noto Sans 10` font. The `xfwm4` compositor is disabled (`use_compositing=false`).
- The bottom panel is `48px`, panel launcher icons are `28px`, and system tray icons are `24px`. The `whiskermenu` plugin is used when available; otherwise XFCE's built-in `applicationsmenu` is used.
- The wallpaper is `safebox-wallpaper.png`; if the image is unavailable, the desktop background falls back to `#1e222a`.
- `nm-applet` autostart is hidden to avoid a misleading “Network management is not active” tray message. The host timezone is passed as a validated `TZ` value; if none is valid, the guest timezone is used as a safe fallback.
- `gio` checksum metadata is set for XFCE desktop shortcuts so they are trusted launchers.
- The embedded RootFS desktop shortcuts launch Firefox ESR (`firefox-esr`), Mousepad (`mousepad`), Thunar (`thunar`), XFCE Task Manager (`xfce4-taskmanager`), and XFCE Terminal (`xfce4-terminal`).

### Security profiles, display, and resources

- There are three session profiles: **Strict** — Isolated RootFS, network/audio/sharing/writable overlay off; **Balanced** — Isolated RootFS, network and audio on, sharing and writable overlay off; **Developer** — Isolated RootFS, network, audio, and ephemeral writable OverlayFS on, sharing off. Seccomp is enabled and clipboard sharing and experimental `sudo` are off in all three. (Host Read-Only can be selected separately as a sandbox mode.)
- The profile indicator follows the active mode and permissions. Manual permission combinations are shown as a custom state; there is no empty profile placeholder. Permission choices are not saved to persistent settings.
- GUI resolutions are `800x600`, `1024x576`, `1024x768`, `1280x720`, `1366x768`, `1600x900`, and `1920x1080`; the default is `1024x576`. If a selection exceeds the available work area, the interface warns and fits the session to the available size. Xephyr supports resizing (`-resizeable`).
- The memory setting is a **RAM limit**, not a disk quota: Cgroup v2 applies `MemoryMax` and disables swap with `MemorySwapMax=0`. `/home/safebox` is a temporary, per-session `tmpfs`; its contents do not persist after the session.

### Security architecture and diagnostics

- Bubblewrap separates user, PID, UTS, IPC, Cgroup, and network namespaces (`--unshare-all`; `--share-net` is added only when network access is enabled), unconditionally drops all capabilities (`--cap-drop ALL`), and blocks nested user namespaces when supported (`--disable-userns --assert-userns-disabled`). The guest hostname is `safebox-sandbox`.
- A classic BPF (cBPF) Seccomp filter is enabled by default and `no_new_privs` is applied (expanded high-risk syscall denylist + `socket()` domain allowlist for `AF_UNIX`, `AF_INET`, `AF_INET6`, and `AF_NETLINK`). Cgroup v2 also enforces CPU, RAM, swap, and task limits.
- The embedded `rootfs.squashfs` is mounted read-only. Session paths such as `/home/safebox`, `/tmp`, `/var`, and `/run` are prepared as temporary `tmpfs` filesystems.
- Each Xephyr session launches with `-tst` (XTEST disabled) and a `0600` `Xauthority` cookie (without the host hostname) mounted read-only inside the guest. When the text clipboard bridge is enabled, ANSI/OSC, NUL, and BiDi control sequences are sanitized.
- Direct CLI usage: `safebox-core --mode <host|rootfs> --desktop <xfce|openbox|icewm|auto> [--net] [--audio] [--share] [--import-file <path>] [--experimental-writable] [--experimental-sudo]`. Inspect the active session with `safebox-core status --json` and stop it with `safebox-core stop`. In the GUI Console, enter `developer` to enable developer commands, then run `test ultra` for the diagnostic suite.

## 📋 Supported systems

| System | Status |
|---|---|
| Debian 12 (Bookworm) / Pardus 23 / Debian 13 (Trixie) | GUI (`Libadwaita >= 1.2`) and runtime supported (`fuse-overlayfs` fallback for older `bwrap`). |
| Ubuntu 22.04 LTS / 24.04 LTS and derivatives | GUI (`Libadwaita >= 1.2`) and runtime supported; optional `debian/apparmor/safebox-core` draft provided for `apparmor_restrict_unprivileged_userns=1`. |
| Arch Linux (`x86_64`) | Packaging is supported through `packaging/arch/PKGBUILD`. |
| ARM64 (`aarch64`) | CI cross-compilation is available; live ARM64 runtime has not been verified. |

## 🚀 Installation, packaging, and running

### Prebuilt distribution packages (recommended)

Download the package for your distribution from [GitHub Releases (Latest)](https://github.com/winexee/safebox/releases/latest) and verify with `SHA256SUMS.txt`:

| Distribution | Package | Install Command |
|---|---|---|
| **Debian 12 (Bookworm) / LMDE 6** | `safebox_2.6.0-1_debian12_amd64.deb` | `sudo apt install ./safebox_2.6.0-1_debian12_amd64.deb` |
| **Pardus 23** | `safebox_2.6.0-1_pardus23_amd64.deb` | `sudo apt install ./safebox_2.6.0-1_pardus23_amd64.deb` |
| **Debian 13 (Trixie)** | `safebox_2.6.0-1_debian13_amd64.deb` | `sudo apt install ./safebox_2.6.0-1_debian13_amd64.deb` |
| **Ubuntu 24.04+ / Mint 22+ / Pop!_OS** | `safebox_2.6.0-1_ubuntu24.04_amd64.deb` | `sudo apt install ./safebox_2.6.0-1_ubuntu24.04_amd64.deb` |
| **Generic Debian/Ubuntu (`glibc 2.36+`)** | `safebox_latest_amd64.deb` | `sudo apt install ./safebox_latest_amd64.deb` |
| **Arch Linux / EndeavourOS / Manjaro / CachyOS** | `safebox-2.6.0-1-x86_64.pkg.tar.zst` | `sudo pacman -U ./safebox-2.6.0-1-x86_64.pkg.tar.zst` |

```bash
curl -fLO https://github.com/winexee/safebox/releases/latest/download/safebox_latest_amd64.deb
curl -fLO https://github.com/winexee/safebox/releases/latest/download/SHA256SUMS.txt
sha256sum -c --ignore-missing SHA256SUMS.txt
sudo apt install ./safebox_latest_amd64.deb
```

The package declares `fuse3` for mounting the embedded RootFS and provides `squashfuse`/`squashfs-tools` alternatives; `uidmap` (for Multi-UID `--experimental-sudo`), `xsel | xclip` (for the text clipboard bridge), and `debootstrap` are suggested. After installation, launch the application with `safebox`; uninstall it with `sudo apt remove safebox`.

### Build and install from source

On Ubuntu 24.04+ / Debian 13+, install Rust `1.82+` and the runtime dependencies, then run:

If Ubuntu's packaged Rust version is older than `1.82`, install the current `stable` toolchain with [rustup](https://rustup.rs/) before building.

```bash
sudo apt update
sudo apt install build-essential bubblewrap xserver-xephyr x11-utils x11-xserver-utils dbus-x11 dbus-daemon openbox tint2 pcmanfm xterm pkexec python3 python3-gi python3-gi-cairo gir1.2-gtk-4.0 gir1.2-adw-1 librsvg2-common adwaita-icon-theme gsettings-desktop-schemas fuse3 squashfuse squashfs-tools systemd
```

Optionally install `uidmap` for Multi-UID experimental `sudo` and `xsel` or `xclip` for the text clipboard bridge.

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

If the source tree does not contain the bundled RootFS image, SafeBox can use Host Read-Only mode. To build the image separately, install `mmdebstrap` or `debootstrap` and `squashfs-tools`, then run:

```bash
sudo ./scripts/build-rootfs.sh --comp zstd --output usr/share/safebox/rootfs.squashfs
```

`scripts/build-rootfs.sh` enables `${SUITE}-updates` and `${SUITE}-security` with `signed-by`, runs `apt-get upgrade`, and embeds `/etc/safebox-rootfs-build.info` and `/etc/safebox-rootfs-manifest.txt` inside the image (with optional `--manifest-output <path>` export).

To install an optional Ubuntu RootFS, run `sudo safebox-setup`; non-interactive setup is available with `sudo safebox-setup --yes`.

### Arch Linux

Build and install using the repository's `packaging/arch/PKGBUILD`:

```bash
cd packaging/arch
makepkg -si
```

The recipe targets `x86_64`. `debootstrap`, `xsel`, and the SquashFS mount/extraction tools are optional dependencies.

### Snap

The repository's `snap/snapcraft.yaml` defines a `core24` Snap with `classic` confinement. Build it on a system with Snapcraft, then install from the Store:

```bash
snapcraft
sudo snap install safebox --classic
```

`classic` confinement is required for Bubblewrap namespaces, Cgroups, and RootFS setup.

## ⚠️ Known limitations

- In default sessions, you cannot install packages with `sudo`, `apt install`, or `snap`: the RootFS is read-only, session work areas are temporary `tmpfs` filesystems, and `no_new_privs` prevents privilege escalation. (In Isolated RootFS mode, optional `--experimental-writable` and `--experimental-sudo` flags enable an ephemeral writable OverlayFS and, when `uidmap` + `/etc/subuid`–`/etc/subgid` are available, a Multi-UID user namespace with `--tmp-overlay /`—falling back to a single-UID wrapper otherwise—without ever granting real host root privileges or leaving subuid-owned files on the host.)
- `debian/apparmor/safebox-core` uses `flags=(unconfined)` purely as an optional `userns` compatibility draft on Ubuntu 24.04+; it does not provide mandatory AppArmor confinement, and SafeBox falls back safely to the single-UID path when it is not installed.
- SafeBox shares the host Linux kernel and does not provide full hardware/kernel isolation. Use a QEMU/KVM virtual machine for heavy system modifications, Windows `.exe`/Wine installation, or malware analysis.
- Portable `.AppImage` files that need no installation can be run from the shared folder, when sharing is enabled, with `./application.AppImage --appimage-extract-and-run`. Extraction may use temporary RAM/`tmpfs` space; account for the memory limit.
- Host applications are visible but read-only in Host Read-Only mode. Writable sharing can only be enabled optionally in Isolated RootFS mode.

## 🧪 Verification

Check release versions and README headings with:

```bash
python3 tests/check_version_consistency.py
```

For Rust, ShellCheck, and Python checks, see the project CI workflow or the development commands in [`docs/ARCHITECTURE.md`](docs/ARCHITECTURE.md). The security model and vulnerability reporting instructions are in [`SECURITY.md`](SECURITY.md).

## 📞 License and support

SafeBox is released under the MIT License. Report bugs and request features in [GitHub Issues](https://github.com/winexee/safebox/issues). Report security vulnerabilities through [GitHub Security Advisories](https://github.com/winexee/safebox/security/advisories/new), not public issues.
