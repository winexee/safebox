# SafeBox — Ephemeral, Isolated Linux Desktop

[![License: MIT](https://img.shields.io/badge/License-MIT-yellow.svg)](https://opensource.org/licenses/MIT)
[![Ubuntu](https://img.shields.io/badge/Ubuntu-24.04%20LTS-orange.svg)](https://ubuntu.com/)
[![Release](https://img.shields.io/badge/Release-v2.8.5-brightgreen.svg)](https://github.com/winexee/safebox/releases)
[![Rust](https://img.shields.io/badge/Rust-1.82+-black.svg)](https://www.rust-lang.org/)
[![Python](https://img.shields.io/badge/Python-3.8+-blue.svg)](https://www.python.org/)
[![Bash](https://img.shields.io/badge/Bash-5.0+-red.svg)](https://www.gnu.org/software/bash/)
[![safebox](https://snapcraft.io/safebox/badge.svg)](https://snapcraft.io/safebox)

**[Türkçe dokümantasyon (README.md)](README.md)** · **[Architecture and developer guide](docs/ARCHITECTURE.md)** · **[Supply-chain security](docs/SUPPLY_CHAIN.md)** · **[Security policy](SECURITY.md)**

SafeBox is a **Rust** and **Bubblewrap**-based Linux desktop sandbox that provides **layered application and filesystem isolation** (defense-in-depth). It helps protect your personal files and host system directories inside a disposable session, but it is not a hypervisor or virtual machine (VM) and shares the host's Linux kernel.

**v2.8.5:** Maintenance release adding a dedicated Pardus 25 (`debian:trixie` compatibility target) `.deb` package (`safebox_2.8.5-1_pardus25_amd64.deb`) alongside `--experimental-sudo` (`dpkg`/`apt install` `PATH`, writable ephemeral `/etc` accounts, and `0700` `fuse-overlayfs` masks), `rootfs clean-cache` lock/FUSE checks, SafeBox icon validation, and `Custom` (`Özel`) profile language-switch persistence (GTK 4.8.3 / Libadwaita 1.2.2 compatible). Published packages bundle the XFCE `rootfs.squashfs` image; `Host Read-Only` runs only when explicitly selected.

> **Isolation boundary:** SafeBox provides layered application and filesystem isolation, not hardware virtualization. Guest applications share the host Linux kernel. For real malware analysis or kernel-level separation, use a hardware-virtualized VM such as QEMU/KVM.

## Features

### Modern 6-Page Interface (GTK 4.8.3 / Libadwaita 1.2.2)

- **Six organized sections:** `Overview`, `Resources & Display`, `Permissions & Sharing`, `Console & Diagnostics`, `Settings`, and `About`.
- **Pardus 23 / Debian 12 compatibility:** Application styles (`usr/share/safebox/style.css`) load via `load_from_data` without GTK 4.10+ or Libadwaita 1.4+ only widgets. Supports both light and dark themes.
- **Read-only Overview:** Displays session status, a single dynamic `Start`/`Stop` action, a `Diagnostics` shortcut, and four read-only summary rows (`Active Profile`, `Resource Allocation`, `Display Configuration`, `Isolation & Masking`).
- **Dynamic OS detection, signed updates, and supply-chain security:** The `Target System` row in `About` reads the running operating system from `/etc/os-release`. The sidebar footer performs periodic background version checks using only the Python standard library and color-codes the status (`Up to date` green, `Update available` red, `Offline` and `Check failed` neutral). The `Version & Updates` section in `About` displays package integrity/signature status, provides a manual `Check for Updates` button, and runs an `Adw.MessageDialog`-confirmed updater enforcing official GitHub Releases URL prefixes, `SHA256SUMS.txt` (`hmac.compare_digest`), and fail-closed `minisign` (Ed25519) signature verification when configured; releases also publish a CycloneDX 1.5 SBOM (`safebox-sbom.cdx.json`) and build provenance ([`docs/SUPPLY_CHAIN.md`](docs/SUPPLY_CHAIN.md)).
- **RootFS Management Center and Wayland architectural preparation:** The `RootFS Management Center` in `Settings` shows version, disk/cache usage, core component/package summary, integrity verification, confirmed cache cleanup, and `.prev` rollback while locking maintenance actions during active sessions. A modular `DisplayBackend` layer in `safebox-core` preserves the default `Xephyr` (`x11`) flow while preparing `--display-backend` for future Wayland support.
- **Optional session security report:** Disabled by default; when enabled in `Settings`, records profile, active mechanisms, open permissions, CPU/RAM summary, duration, file counts, watchdog alerts, and security check results without file contents or personal paths, with `0600` JSON and lightweight PDF export in `Console & Diagnostics`.
- **Expanded background Diagnostics scan:** Clicking `Diagnostics` runs a non-blocking background health scan covering `safebox-core` version and `--ram-mb` flag compatibility, required system tools (`bwrap`, `Xephyr`, `systemd-run`, `dbus-daemon`, `fuse-overlayfs`), `/dev/fuse` and userns permissions, RootFS and `settings.json` integrity, and recent engine log errors, outputting actionable `[INFO]`, `[OK]`, `[WARN]`, and `[ERROR]` results.

### Desktop Environment: XFCE

- **XFCE** is the default desktop inside the embedded RootFS (`Arc-Dark` theme, `Papirus-Dark` icons, `DMZ-White` cursor, `Noto Sans 10`, `xfwm4` compositing disabled).
- Embedded RootFS shortcuts include Firefox ESR (`firefox-esr`), Mousepad (`mousepad`), Thunar (`thunar`), XFCE Task Manager (`xfce4-taskmanager`), and XFCE Terminal (`xfce4-terminal`).
- In Host Read-Only mode, if XFCE is not installed on the host, SafeBox falls back to lightweight **Openbox + `tint2`** with host applications (`/usr/share/applications`) mounted read-only.

### Resources and Display

- **CPU and RAM limits:** Configure CPU core count and RAM limit in MB (`Cgroup v2` `MemoryMax`) via centered steppers; high RAM selections trigger a headroom warning that also checks `/proc/meminfo` `MemAvailable`. The memory limit is RAM, not disk quota; `/home/safebox` and `/tmp` are mounted as per-session in-memory `tmpfs` (`50% MemTotal` kernel default), so reported guest capacity equals half of host total RAM, stored files share the `MemoryMax` RAM pool with guest apps, and everything resets on exit.
- **Process (PIDs) limit and Swap:** Configure maximum concurrent tasks (`512`, `1536`, `2048`) and disable disk swap (`MemorySwapMax=0`) from `Resources & Display`.
- **Virtual Display:** Choose resolutions from `800x600` to `1920x1080` (default `1024x576`) or enable `Start fullscreen`. Xephyr runs resizable (`-resizeable`) with `-tst` (XTEST disabled) and a per-session `0600` `Xauthority` cookie; the window title is localized in TR/EN via `SAFEBOX_LANG` (`SafeBox Güvenli Çalışma Alanı` / `SafeBox Secure Workspace`) and dock branding is matched via `-name SafeBoxWorkspace` (`WM_CLASS`) and `safebox-workspace.desktop`.

## Security Profiles (`Strict`, `Balanced`, `Flexible`)

SafeBox requires selecting a security profile before starting a session. Profiles apply a starting preset on **Isolated RootFS (XFCE)**; permission toggles are session-only and are never written to persistent config files.

- **Strict:** Keeps network, audio, file sharing, and writable system layers disabled; suited for inspecting untrusted files or documents completely offline.
- **Balanced:** Enables network and audio for everyday isolated browsing and media while keeping file sharing and writable system layers disabled.
- **Flexible:** Adds a temporary writable system layer (OverlayFS) on top of network and audio for ephemeral testing inside the session; all system changes are discarded when the session closes.

| Option / Permission | Strict | Balanced | Flexible |
|---|---|---|---|
| **Sandbox Mode** | Isolated RootFS (XFCE) | Isolated RootFS (XFCE) | Isolated RootFS (XFCE) |
| **Seccomp Filter** | On | On | On |
| **Network Access** | Off | On | On |
| **Audio Access** | Off | On | On |
| **Temporary Writable Layer (OverlayFS)** | Off | Off | On |
| **Writable Shared Folder** | Off | Off | Off |
| **Experimental `sudo`** | Off | Off | Off |
| **Clipboard Sharing** | Off | Off | Off |
| **Strict Seccomp / Identity Mask / Landlock / Quarantine / Non-dumpable** | Off (opt-in) | Off (opt-in) | Off (opt-in) |
| **PIDs Limit / Disable Swap** | `1536` / On | `1536` / On | `1536` / On |

**Custom profile state:** After choosing a profile, manually changing any session option (network, audio, Seccomp, strict Seccomp, identity masking, Landlock, quarantine export, OverlayFS, shared folder, experimental `sudo`, clipboard mode/size, PIDs limit, or swap toggle) switches the active profile indicator to **Custom**. Clicking any preset button resets session toggles back to that preset.

## Permissions & Sharing Options

Every control on the `Permissions & Sharing` page is documented below in plain terms:

### Network access (`chk_net`)
- **What it does:** Controls whether apps inside the sandbox can reach the internet and local network.
- **When enabled:** Browsers and other apps share the host network connection to access online resources.
- **When disabled / Security note:** The network namespace stays isolated with no external connectivity. Enabling it shares the host network and abstract Unix sockets, so keep it off unless needed.

### Block local network connections too — Strict Seccomp (`chk_strict_seccomp`)
- **What it does:** When network access is off, also blocks apps inside the sandbox from opening even local (`localhost` / `127.0.0.1` / `::1`) sockets.
- **When enabled:** `AF_INET` and `AF_INET6` socket creation is denied via Seccomp (and TCP ports are additionally blocked via Landlock on supported kernels).
- **When disabled / Security note:** Safe to leave off for everyday use. Automatically disabled while `Network access` is enabled or `Seccomp` is disabled.

### Audio access (`chk_audio`)
- **What it does:** Controls whether sandboxed apps can play sound or access audio devices.
- **When enabled:** Media, video, and meeting apps connect to the host audio server (PipeWire/PulseAudio).
- **When disabled / Security note:** The session runs silent. Enabling audio shares the host audio socket and may expose microphone access.

### Seccomp system-call filter (`chk_seccomp`)
- **What it does:** Filters high-risk Linux kernel system calls made by apps inside the sandbox.
- **When enabled:** Enabled by default; blocks dangerous kernel and namespace calls and restricts socket families.
- **When disabled / Security note:** Expands the kernel attack surface significantly and displays a `Reduced defense` warning badge. Keep enabled unless troubleshooting.

### Hide computer name and time zone — Identity & UTC Masking (`chk_identity_mask`)
- **What it does:** Standardizes the guest hostname, timezone, and locale so apps cannot read host identity traits.
- **When enabled:** Generates a random `safebox-xxxxxxxx` hostname on each launch and sets `TZ=UTC` and `C.UTF-8`.
- **When disabled / Security note:** Uses the default `safebox-sandbox` hostname and the host timezone. Recommended for privacy-focused browsing.

### Extra file access lock — Landlock LSM (`chk_landlock`)
- **What it does:** Adds an in-kernel Landlock filesystem policy restricting apps to explicitly allowed folders.
- **When enabled:** Enforces Landlock ABI v1–v4 path restrictions (requires Linux `5.13+`).
- **When disabled / Security note:** Relies on standard Bubblewrap mount isolation. Automatically skipped on unsupported kernels or when `Experimental sudo` is enabled.

### Extra startup memory protection — Non-dumpable (`chk_non_dumpable`)
- **What it does:** Marks the pre-exec guest wrapper non-dumpable (`PR_SET_DUMPABLE=0`) to harden startup memory against inspection.
- **When enabled:** Adds extra memory protection during the startup wrapper step.
- **When disabled / Security note:** Standard runtime core dump protection (`RLIMIT_CORE=0`) and PID namespace isolation remain active automatically.

### Safe file export folder — Quarantine (`chk_quarantine_export`)
- **What it does:** Provides a controlled one-way export folder for moving files out of the sandbox safely.
- **When enabled:** Regular files placed in `/home/safebox/Karantina-Cikis` are copied on session exit into `~/SafeBox-Karantina/<UTC-id>/` with mode `0600` (non-executable); symlinks, hardlinks, and special files are rejected.
- **When disabled / Security note:** All files created inside the session are discarded on exit. If `Writable shared folder` is also active, the UI notes that direct sharing bypasses the one-way quarantine boundary.

### Temporary writable system layer — OverlayFS (`chk_experimental_writable`)
- **What it does:** Allows modifying normally read-only system directories (`/usr`, `/etc`, `/var`) during the session.
- **When enabled:** Useful for trying temporary package or config changes; all modifications are discarded on exit (enabled by default in the `Flexible` profile).
- **When disabled / Security note:** System directories stay read-only. Available only in `Isolated RootFS` mode; host system files are never modified.

### Writable shared folder (`chk_share`)
- **What it does:** Mounts `~/SafeBox-Paylasim` from your host into the sandbox with read/write access.
- **When enabled:** Allows direct two-way file transfer between the host and the sandbox.
- **When disabled / Security note:** No host folder is writable from the sandbox. Enabling it lets sandboxed apps write persistent files to that folder; available only in `Isolated RootFS` mode.

### `sudo` / Elevated privileges — Experimental (`chk_experimental_sudo`)
- **What it does:** Runs an `Isolated RootFS` session as container `root` (`uid=0`) with `sudo` support.
- **When enabled:** Combined with `OverlayFS`, lets you run `apt` or system modifications inside the session. Uses a Multi-UID user namespace when `uidmap` (`newuidmap`/`newgidmap` and `/etc/subuid`–`/etc/subgid`) is available, or falls back to a single-UID wrapper.
- **When disabled / Security note:** Runs as an unprivileged user with `no_new_privs`. Enabling it **never** grants real host root privileges, but expands the in-container privilege surface and disables Landlock while active.

### Clipboard sharing and size limit (`clipboard_combo`, `clipboard_size_combo`)
- **What it does:** Controls the plain-text clipboard bridge direction and maximum payload per sync (`64 KiB`, `256 KiB` default, `1 MiB`).
- **When enabled:** Transfers plain text only (`Host to Sandbox`, `Sandbox to Host`, or `Bidirectional`) while stripping unsafe ANSI/OSC, NUL, and BiDi control sequences (requires `xclip` or `xsel` on the host).
- **When disabled / Security note:** Defaults to `Off`, keeping host and sandbox clipboards isolated. `Sandbox to Host` and `Bidirectional` carry password/token leak risks and display a high-impact warning badge.

### Multi-file transfer queue and drag-and-drop (`btn_import_file`, `Gtk.DropTarget`)
- **What it does:** Stages multiple regular files selected, dropped, or opened via `Open with SafeBox` (`safebox --import %F`) sequentially in a background queue (up to `64` files, `256 MiB` per file) as `0400` read-only copies.
- **When used:** Displays file type, size, SHA-256 digest, status badge, and progress bar per item; files appear read-only under `~/Imported` inside the sandbox while leaving host originals untouched.
- **When unused / Security note:** Directories, symlinks, hardlinks, special files, and files over `256 MiB` are rejected; cancelling or encountering an error cleanly removes partial `.tmp` copies.

## Supported Systems

| System | Status |
|---|---|
| Debian 12 (Bookworm) / Pardus 23 / LMDE 6 | GUI (`GTK 4.8.3+`, `Libadwaita >= 1.2`) and runtime supported (`glibc 2.36+`). |
| Debian 13 (Trixie) / Pardus 25 | GUI (`Libadwaita >= 1.2`) and runtime supported. |
| Ubuntu 22.04 LTS / 24.04 LTS and derivatives (Mint, Pop!_OS, Zorin) | GUI (`Libadwaita >= 1.2`) and runtime supported; optional `debian/apparmor/safebox-core` draft provided for `apparmor_restrict_unprivileged_userns=1`. |
| Arch Linux and derivatives (`x86_64` — EndeavourOS, Manjaro, CachyOS) | Supported via `packaging/arch/PKGBUILD` and published `.pkg.tar.zst` package. |
| ARM64 (`aarch64`) | CI cross-compilation is available; live ARM64 runtime has not been verified. |

## Installation, Packaging, and Running

### Prebuilt Distribution Packages (Recommended)

Download the `v2.8.5` package for your distribution from [GitHub Releases (Latest)](https://github.com/winexee/safebox/releases/latest) and verify with `SHA256SUMS.txt`:

| Distribution | Package | Install Command |
|---|---|---|
| **Debian 12 (Bookworm) / LMDE 6** | `safebox_2.8.5-1_debian12_amd64.deb` | `sudo apt install ./safebox_2.8.5-1_debian12_amd64.deb` |
| **Pardus 23** | `safebox_2.8.5-1_pardus23_amd64.deb` | `sudo apt install ./safebox_2.8.5-1_pardus23_amd64.deb` |
| **Debian 13 (Trixie)** | `safebox_2.8.5-1_debian13_amd64.deb` | `sudo apt install ./safebox_2.8.5-1_debian13_amd64.deb` |
| **Pardus 25** | `safebox_2.8.5-1_pardus25_amd64.deb` | `sudo apt install ./safebox_2.8.5-1_pardus25_amd64.deb` |
| **Ubuntu 24.04+ / Mint 22+ / Pop!_OS** | `safebox_2.8.5-1_ubuntu24.04_amd64.deb` | `sudo apt install ./safebox_2.8.5-1_ubuntu24.04_amd64.deb` |
| **Generic Debian/Ubuntu (`glibc 2.36+`)** | `safebox_latest_amd64.deb` | `sudo apt install ./safebox_latest_amd64.deb` |
| **Arch Linux / EndeavourOS / Manjaro / CachyOS** | `safebox-2.8.5-1-x86_64.pkg.tar.zst` | `sudo pacman -U ./safebox-2.8.5-1-x86_64.pkg.tar.zst` |

> **Pardus 25 compatibility note:** `safebox_2.8.5-1_pardus25_amd64.deb` is built and clean-install verified in CI inside a `debian:trixie` container targeting Debian 13 / Pardus 25 `glibc` (`<= 2.41`) and package dependency compatibility; it has not been separately runtime-tested on a bare-metal Pardus 25 installation.

```bash
curl -fLO https://github.com/winexee/safebox/releases/latest/download/safebox_latest_amd64.deb
curl -fLO https://github.com/winexee/safebox/releases/latest/download/SHA256SUMS.txt
sha256sum -c --ignore-missing SHA256SUMS.txt
sudo apt install ./safebox_latest_amd64.deb
```

The package declares `fuse3` and `fuse-overlayfs` along with `squashfuse`/`squashfs-tools` alternatives; `uidmap` (for Multi-UID `--experimental-sudo`), `xsel | xclip` (for the text clipboard bridge), and `debootstrap` are suggested. Launch with `safebox`; uninstall with `sudo apt remove safebox`.

### Build and Install from Source

Install Rust `1.82+` (use [rustup](https://rustup.rs/) if your distro packages an older Rust) and runtime dependencies:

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

To build the embedded Debian RootFS image locally, install `mmdebstrap` (or `debootstrap`) and `squashfs-tools`, then run:

```bash
sudo ./scripts/build-rootfs.sh --comp zstd --output usr/share/safebox/rootfs.squashfs
```

### Arch Linux

Build and install locally using `packaging/arch/PKGBUILD` (`x86_64`):

```bash
cd packaging/arch
makepkg -si
```

### Snap

The repository's `snap/snapcraft.yaml` defines a `core24` Snap with `classic` confinement (required for Bubblewrap namespaces and Cgroups). To install a locally built `.snap` package:

```bash
snapcraft
sudo snap install --dangerous --classic ./safebox_*.snap
```

To install from the Snap Store (note: the Snap Store channel may trail the latest GitHub Releases version):

```bash
sudo snap install safebox --classic
```

## Threat Model and Known Limitations

SafeBox provides **layered application and filesystem isolation** to reduce risk during everyday browsing, file inspection, and temporary experiments, but it is not a hypervisor/VM:

- **Shared Linux kernel:** Guest processes share the host Linux kernel. It does not replace hardware virtualization (QEMU/KVM) against kernel zero-day vulnerabilities.
- **Intentional communication channels:** Network sharing (`--share-net`) exposes the host network and abstract Unix sockets; audio sharing may expose the microphone; clipboard sharing (especially Sandbox to Host) increases data-leak risk; hardware GPU passthrough remains disabled by design.
- **Non-dumpable and `execve()` boundary:** The Linux kernel resets the `dumpable` flag across `execve()` of non-setuid binaries, so post-exec core dump protection is enforced by `RLIMIT_CORE=0`, while `ptrace` isolation relies on PID namespaces and Seccomp.
- **Landlock kernel requirements:** Filesystem rules require Linux `5.13+` and TCP port blocking requires Linux `6.7+`; older kernels and `--experimental-sudo` sessions fall back gracefully.
- **Non-systemd environments:** Without `systemd-run`, Cgroup v2 limits cannot be enforced and SafeBox fails closed with exit code `107`.
- **Direct CLI usage:** Run `safebox-core --mode <host|rootfs> --desktop <xfce|openbox|icewm|auto> [--display-backend <x11|wayland>] [--ram-mb <MB>] [--fullscreen] [--pids-max <N>] [--allow-swap] [--strict-seccomp] [--identity-mask] [--quarantine-export] [--landlock] [--non-dumpable] [--import-file <path>]... [--experimental-writable] [--experimental-sudo]`. Inspect with `safebox-core status --json`, manage RootFS with `safebox-core rootfs <info|verify|clean-cache|rollback> --json`, and stop with `safebox-core stop`.

## Verification and Tests

`v2.8.5` is verified with **134 Rust tests** (`90` `safebox-core` + `15` `cli_integration` + `29` `safebox-setup`), **82 Python unit tests**, a headless GTK4/Libadwaita GUI smoke test, and version consistency validation:

```bash
python3 tests/check_version_consistency.py
cargo test
python3 tests/test_safebox.py
GTK_A11Y=none python3 tests/gui_smoke.py
```

See [`docs/ARCHITECTURE.md`](docs/ARCHITECTURE.md) for architecture and developer workflows, and [`SECURITY.md`](SECURITY.md) for the security policy.

## License and Support

SafeBox is released under the MIT License. Report bugs and feature requests via [GitHub Issues](https://github.com/winexee/safebox/issues). Report security vulnerabilities privately through [GitHub Security Advisories](https://github.com/winexee/safebox/security/advisories/new).
