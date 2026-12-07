# Security Policy

## Overview

SafeBox is a Linux **namespace and seccomp-BPF container desktop** powered by Bubblewrap (`bwrap`), `Xephyr`, and `systemd --user` cgroup v2 scopes.

> **Important:** SafeBox is **NOT** a hardware Virtual Machine (VM). It shares the host Linux kernel with the sandboxed desktop. Do not rely on it as an impenetrable hypervisor boundary against kernel-level 0-day exploits.

---

## Supported Platforms & Versions

| Version / Target | Status | Notes |
|------------------|--------|-------|
| **SafeBox `2.1.x`** | Supported | Current release branch |
| **SafeBox `< 2.1.0`** | Unsupported | Upgrade to `2.1.x` for hardened kill switch, watchdog, and seccomp fixes |
| **Host OS** | Supported on Ubuntu 24.04 LTS / 22.04 LTS, Debian, Arch Linux | Requires Linux user namespaces, Bubblewrap (`bwrap`), `Xephyr`, `systemd --user` with Cgroup v2 (`cpu` & `memory` controllers), and GTK4/Libadwaita for GUI |

---

## Reporting a Vulnerability

If you discover a sandbox escape, seccomp bypass, mount leak, privilege escalation bug in `safebox-setup` / `safebox-core`, or unsafe file handling:

1. **Do not** post working exploit payloads publicly in regular issue trackers.
2. Submit a private report via **GitHub Security Advisories** at:
   - <https://github.com/winexee/safebox/security/advisories/new>
3. For non-sensitive hardening suggestions or packaging issues without exploit risk, open a standard issue at:
   - <https://github.com/winexee/safebox/issues>

Please include:
- SafeBox version (`safebox-core --version`), host kernel (`uname -r`), distro, and packaging format (`.deb`, source build, Arch, or Snap).
- Mode (`host` or `rootfs`), enabled flags (`NET`, `AUDIO`, `SHARE`, `SECCOMP`), and minimal reproduction steps.

---

## Security Defaults & Session Isolation

SafeBox follows **fail-closed, least-privilege defaults** in both CLI and GUI:

| Control | Default | Behavior |
|---------|---------|----------|
| **Seccomp BPF (`seccomp`)** | **Enabled (`true`)** | Denies high-risk syscalls (`unshare`, `setns`, `mount`, `bpf`, `userfaultfd`, `io_uring_*`, `kexec_load`, `keyctl`, `ptrace`, etc.) with `-EPERM`; rejects namespace-creation flags on `clone` and returns `-ENOSYS` on `clone3` (`x86_64` and `aarch64`). |
| **Network (`net`)** | **Disabled (`false`)** | Unshares the network namespace (`--unshare-net`) and omits host `/etc/resolv.conf` unless explicitly enabled. |
| **Audio (`audio`)** | **Disabled (`false`)** | PulseAudio and PipeWire sockets are not mounted into the guest unless enabled. |
| **Writable Share (`shared_folder`)** | **Disabled (`false`)** | Even when requested in GUI, disabled automatically in Instant Host Read-Only mode. |
| **GPU / Host X11 (`DRI`, `:0`)** | **Disabled (not configurable)** | Host GPU nodes (`/dev/dri`, NVIDIA) and host `:0` X11 sockets are never bound into the container. |
| **Permission Persistence** | **Never saved** | Security-expanding permissions are session-only (`default_user_settings()` and `load_user_settings()` discard permission fields). |
| **File Import (`--import-file`)** | **Private & Read-Only** | Validates regular host files (`<= 256 MiB`, requires `16 MiB` free headroom), copies to a `0600` per-user temporary file, and mounts it `--ro-bind` at `/home/safebox/Imported/<filename>`. |

---

## Host Read-Only vs. Isolated RootFS Isolation Differences

- **Instant Host Read-Only Mode (`--mode host`, default):**
  - Binds curated host system paths (`/usr`, `/bin`, `/lib*`, `/sbin`) and selected non-sensitive `/etc` entries **read-only**, omitting or masking sensitive credential paths (`/etc/shadow`, `/etc/gshadow`, `/etc/sudoers`, `/etc/ssl/private`).
  - Excludes `/home`, `/root`, `/mnt`, `/media`, and host removable/block devices.
  - Because host binaries and global configuration under `/usr` and allowlisted `/etc` entries are readable inside the sandbox, **any sensitive data placed in world-readable host system directories or `/usr` could be readable by guest processes** (though not writable).
- **Isolated RootFS Mode (`--mode rootfs`):**
  - Boots an isolated Debian/Ubuntu filesystem tree installed under `/var/lib/safebox/rootfs` (mounted `--ro-bind`).
  - Does not expose host `/usr` packages or host `/etc` configuration files (except resolver `/etc/resolv.conf` and, when present, `/run/systemd/resolve` when `NET=1`), and optionally supports a writable `~/SafeBox-Paylasim` bind when explicitly enabled.

---

## Known Limitations & Operational Risks

1. **Shared Linux Kernel:** Kernel vulnerabilities can cross container/namespace boundaries. Keep the host kernel patched.
2. **X11 Inside Xephyr (`-nolisten tcp`):** Applications inside the container share one nested X11 display server (`Xephyr`); X11 clients within the same sandbox session are not isolated from each other (clipboard/input inside the nested session).
3. **Enabling Network, Audio, or Writable Share:**
   - `NET=1` exposes host/LAN network interfaces and **Linux abstract Unix domain sockets** (`@\0...` sockets such as abstract Xorg/Xwayland or IPC sockets authenticated by `SO_PEERCRED` are network-namespace-scoped, not mount-namespace-scoped).
   - `AUDIO=1` exposes host PulseAudio/PipeWire sockets, permitting audio playback and potential host microphone capture.
   - `SHARE=1` allows persistent host disk writes inside `~/SafeBox-Paylasim`.
   - `SECCOMP=0` disables syscall filtering and substantially widens kernel attack surface; SafeBox displays an explicit warning badge when turned off.
4. **Host Telemetry & Logs:** Guest session changes vanish when ephemeral tmpfs mounts exit, while host-side launcher logs (`~/.local/share/safebox/safebox-engine.log`) remain on the host user account for diagnostics.
5. **AppArmor User Namespace Restrictions (Ubuntu 24.04+):** If `kernel.apparmor_restrict_unprivileged_userns=1` blocks unprivileged Bubblewrap user namespaces, `bwrap` cannot initialize container namespaces unless permitted by the host distribution/profile.
6. **Cgroup v2 Telemetry Requirement:** `safebox-core` enforces resource limits fail-closed via `systemd-run --user --scope` (`exit 107` if unavailable). Live memory/CPU telemetry requires readable cgroup v2 `memory.current` and `cpu.stat` (`0::` hierarchy); when missing, SafeBox surfaces an explicit `cgroup_error` instead of fabricating `0%` or `0 MiB`.
7. **Classic Snap Confinement:** Snap packages use `confinement: classic` by necessity because nested `bwrap` user namespaces, `systemd-run`, and `pkexec safebox-setup` cannot run cleanly under strict Snap confinement.
