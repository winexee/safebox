# Security Policy

## Overview

SafeBox is a Linux **namespace and seccomp-BPF container desktop** powered by Bubblewrap (`bwrap`), `Xephyr`, and `systemd --user` cgroup v2 scopes.

> **Important:** SafeBox is **NOT** a hardware Virtual Machine (VM). It shares the host Linux kernel with the sandboxed desktop. Do not rely on it as an impenetrable hypervisor boundary against kernel-level 0-day exploits.

---

## Supported Platforms & Versions

| Version / Target | Status | Notes |
|------------------|--------|-------|
| **SafeBox `2.2.x`** | Supported | Current release branch (`2.2.0`) |
| **SafeBox `< 2.2.0`** | Unsupported | Upgrade to `2.2.x` for embedded SquashFS/`fuse3` support, `TasksMax`/`MemorySwapMax` limits, per-session `Xauthority`, `SECCOMP_RET_KILL_PROCESS`, and symlink hardening |
| **Ubuntu 24.04 LTS+** | Supported (Full Runtime & GUI) | Requires Linux user namespaces, Bubblewrap (`bwrap`), `Xephyr`, `systemd --user` with Cgroup v2 (`cpu` & `memory` controllers), and GTK4/Libadwaita (`>= 1.4`); source builds require Rust `1.82+` (`rustup` if apt `rustc <= 1.75`) |
| **Ubuntu 22.04 LTS** | Supported (Core / CLI only) | `safebox-core`, `safebox-setup`, `bwrap`, and Seccomp work; native apt `gir1.2-adw-1` (`1.1.7`) lacks `>= 1.4` APIs used by `SafeBoxGUI` |
| **Debian 13 (Trixie)+** | Supported (Full Runtime & GUI) | Native `rustc 1.85.1` (`>= 1.82` MSRV) and `gir1.2-adw-1 1.7.6` (`>= 1.4`); Debian 12 (Bookworm) lacks both natively |
| **Arch Linux (`x86_64`)** | Supported | Official `[core]`/`[extra]` packages (`debootstrap` in `[extra]`, `librsvg`, `python-cairo`, `gtk4`, `libadwaita`, `bubblewrap`, `xorg-server-xephyr`, `openbox`, `systemd`) |
| **ARM64 (`aarch64`)** | Static Cross-Compile Only | `safebox-core` (with `aarch64` seccomp cBPF) and `safebox-setup` pass CI static cross-compilation; **live ARM64 runtime is unverified** |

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
| **Seccomp BPF (`seccomp`)** | **Enabled (`true`)** | Denies high-risk syscalls (`unshare`, `setns`, `mount`, `bpf`, `userfaultfd`, `io_uring_*`, `kexec_load`, `keyctl`, `ptrace`, `personality`, `pidfd_getfd`, `process_madvise`, `process_mrelease`, `kcmp`, clock/NUMA/hostname syscalls, etc.) with `-EPERM`; restricts `socket()` domains to `AF_UNIX`, `AF_INET`, `AF_INET6`, and `AF_NETLINK`; rejects namespace-creation flags on `clone`, returns `-ENOSYS` on `clone3`, and kills architecture mismatches with `SECCOMP_RET_KILL_PROCESS` (`x86_64` and `aarch64`). |
| **Bubblewrap Namespaces & Caps** | **Enforced** | Single-UID sessions run with `--unshare-all --unshare-user` (adding `--share-net` only when `NET=1`), unconditional `--cap-drop ALL`, `--clearenv`, `--new-session`, `--die-with-parent`, and `--disable-userns --assert-userns-disabled` when supported by `bwrap`. |
| **Cgroup v2 Limits** | **Fail-closed (`exit 107`)** | Enforces `MemoryMax`, `MemorySwapMax=0`, `TasksMax=1536`, and `CPUQuota` via `systemd-run --user --scope` alongside `taskset` CPU affinity. |
| **Xephyr Authentication (`Xauthority`)** | **Per-session (`0600`)** | Generates a fresh 16-byte `MIT-MAGIC-COOKIE-1` cookie in `0700` `runtime_dir/Xauthority` (`0600`) containing only `safebox-sandbox` + `FamilyWild` (never embedding the real host hostname), launches `Xephyr -auth -nolisten tcp -noreset -tst -extension MIT-SHM`, probes via `xlsclients`, binds it `--ro-bind` at `/run/user/1000/Xauthority`, and removes it on exit. |
| **Experimental `sudo` & Multi-UID (`--experimental-sudo`)** | **Disabled (`false`), RootFS only** | When `newuidmap`/`newgidmap` and valid `/etc/subuid`–`/etc/subgid` ranges exist (and `unshare(CLONE_NEWUSER)` is permitted), maps container `uid=0` to host UID and `1..65535` to subordinate IDs with `--cap-drop ALL` followed by minimal `CAP_CHOWN`/`CAP_DAC_OVERRIDE`/`CAP_FOWNER`/`CAP_SETUID`/`CAP_SETGID`/`CAP_FSETID`, using in-memory `--tmp-overlay /` with `--experimental-writable` so no subuid-owned files remain on host disk. Automatically falls back to the single-UID (`uid=0`) wrapper on setup-phase unavailability (missing `uidmap`/subid/AppArmor denial), while never falling back on real mount/security errors. Never grants real host root privileges. |
| **Network (`net`)** | **Disabled (`false`)** | Unshares the network namespace (`--unshare-net`) and omits/masks `/etc/resolv.conf` (`/dev/null` bind in RootFS mode) unless explicitly enabled. |
| **Audio (`audio`)** | **Disabled (`false`)** | PulseAudio and PipeWire sockets are not mounted into the guest unless enabled. |
| **Writable Share (`shared_folder`)** | **Disabled (`false`)** | Even when requested via CLI or GUI, disabled automatically (`SAFEBOX_SHARE=0`) in Instant Host Read-Only mode. In RootFS mode, `~/SafeBox-Paylasim` rejects symlinks, non-directories, and foreign ownership (`O_DIRECTORY \| O_NOFOLLOW` + UID check). |
| **GPU / Host X11 (`DRI`, `:0`)** | **Disabled (not configurable)** | Host GPU nodes (`/dev/dri`, `/dev/nvidia*`) and host `:0` X11 sockets are never bound into the container. |
| **Permission Persistence** | **Never saved** | Security-expanding permissions are session-only (`default_user_settings()` and `load_user_settings()` discard permission fields). |
| **File Import (`--import-file`)** | **Private & Read-Only** | Rejects symlinks, FIFOs, and non-regular files via `symlink_metadata` + `O_NOFOLLOW \| O_NONBLOCK`; enforces `<= 256 MiB` limit, `16 MiB` free disk headroom, `(dev, ino)` & bounded byte-count/post-copy size TOCTOU checks; stages via `0600` temp file (`.safebox-imported-file.tmp`) -> `0400` (`fchmod`) finalized copy (`safebox-imported-file`) inside `0700` `runtime_dir` and binds `--ro-bind` at `/home/safebox/Imported/<filename>`. |
| **Host Log & Runtime Files** | **Strict `0700` / `0600` + `O_NOFOLLOW`** | `log_dir` (`~/.local/share/safebox`) and `runtime_dir` (`$XDG_RUNTIME_DIR/safebox`) enforce `!symlink`, `uid == euid`, and `0700` while leaving parent `$XDG_RUNTIME_DIR` permissions untouched. `safebox-engine.log` and all runtime artifacts (`safebox.lock`, `safebox-stop.lock`, `safebox-state.json`, `safebox-bwrap.json`, `safebox-seccomp.bpf`, `Xauthority`, `safebox-core.pid`, `safebox-heartbeat`, `safebox-desktop-heartbeat`, `xephyr-closed`) enforce `O_NOFOLLOW \| O_NONBLOCK`, regular-file/`uid`/`(dev, ino)` checks, and `0600` mode, failing closed on tampering. |

---

## Host Read-Only vs. Isolated RootFS Isolation Differences

- **Instant Host Read-Only Mode (`--mode host`, default):**
  - Binds curated host system paths (`/usr`, `/bin`, `/lib*`, `/sbin`) and selected non-sensitive `/etc` entries **read-only**, omitting or masking sensitive credential paths (`/etc/shadow`, `/etc/gshadow`, `/etc/sudoers`, `/etc/ssl/private`) and validating symlinks against escapes.
  - Excludes `/home`, `/root`, `/mnt`, `/media`, and host removable/block devices.
  - Because host binaries and global configuration under `/usr` and allowlisted `/etc` entries are readable inside the sandbox, **any sensitive data placed in world-readable host system directories or `/usr` could be readable by guest processes** (though not writable).
- **Isolated RootFS Mode (`--mode rootfs`):**
  - Uses the embedded zero-Snap Debian Bookworm `rootfs.squashfs` image (mounted read-only via `fuse3`/`squashfuse` at `runtime_dir/rootfs-mnt`, or extracted to `~/.local/share/safebox/rootfs-extracted` via `unsquashfs` after symlink and `~2.2 GiB` free-space checks) or an optional `safebox-setup` Ubuntu RootFS under `/var/lib/safebox/rootfs` (mounted `--ro-bind`).
  - Validates RootFS `/etc` bind targets against arbitrary/escaping symlinks (allowing only standard internal `etc/os-release -> {../,/}usr/lib/os-release` and `etc/resolv.conf -> {../,/}run/systemd/resolve/{stub-resolv,resolv}.conf` links).
  - Does not expose host `/usr` packages or host `/etc` configuration files (except resolver `/etc/resolv.conf` and, when present, `/run/systemd/resolve` when `NET=1`; masks `etc/resolv.conf` with `/dev/null` when `NET=0`), and optionally supports a symlink-hardened writable `~/SafeBox-Paylasim` bind when explicitly enabled.

---

## RootFS Provisioning Security (`safebox-setup`)

- **Path & Symlink Validation:** Inspects every component of target and parent paths (`inspect_path_components_no_symlinks` + `canonicalize` match) and blocks forbidden system directories (including `/`, `/home`, `/root`, `/usr`, `/etc`, `/var/lib`, `/var/run`, `/efi`, `/libx32`, `/lost+found`, etc., or symlinks targeting them).
- **Ownership, Permissions & Concurrency Lock:** Enforces `uid == euid` and non-group/world-writable permissions (`mode & 0o022 == 0`; markers disallow SUID/SGID `0o6022`), protects `.safebox-setup.lock` (`0600`, `O_NOFOLLOW | O_NONBLOCK`, `(dev, ino)` check, non-blocking `flock`), and refuses non-empty unmarked target directories upfront.
- **Atomic Upgrade & Validated Rollback:** Keeps existing working `rootfs` intact through `apt-get`, `debootstrap`, and `chroot` stages inside private `.tmp`, rotating `rootfs -> .old -> .tmp -> rootfs` only after `.tmp` is unmounted, verified, and marked `.safebox-rootfs-complete`. `SetupGuard` validates `.old` backups (`!symlink`, owned dir, zero submounts, complete marker, no in-progress marker) before restoring and leaves corrupted `.old` data untouched rather than deleting user data.
- **Fail-Closed Submount Unmount & Signals:** Parses `/proc/self/mountinfo` (failing closed if unreadable), unmounts submounts under `.tmp` in deepest/parent-child reverse dependency order, re-verifies `mountinfo` afterward (refusing `remove_dir_all` if any mount remains), and handles `SIGHUP`/`SIGINT`/`SIGTERM` (`exit 129/130/143`) deterministically before releasing `SetupLock`.

---

## Known Limitations & Operational Risks

1. **Shared Linux Kernel:** Kernel vulnerabilities can cross container/namespace boundaries. Keep the host kernel patched.
2. **X11 Inside Xephyr (`-nolisten tcp`):** Applications inside the container share one nested X11 display server (`Xephyr`); X11 clients within the same sandbox session are not isolated from each other (clipboard/input inside the nested session).
3. **Enabling Network, Audio, or Writable Share:**
   - `NET=1` exposes host/LAN network interfaces and **Linux abstract Unix domain sockets** (`@\0...` sockets such as abstract Xorg/Xwayland or IPC sockets authenticated by `SO_PEERCRED` are network-namespace-scoped, not mount-namespace-scoped).
   - `AUDIO=1` exposes host PulseAudio/PipeWire sockets, permitting audio playback and potential host microphone capture.
   - `SHARE=1` (RootFS mode only) allows persistent host disk writes inside `~/SafeBox-Paylasim`.
   - `SECCOMP=0` disables syscall filtering and substantially widens kernel attack surface; SafeBox displays an explicit warning badge when turned off.
4. **Host Telemetry & Logs:** Guest session changes vanish when ephemeral tmpfs mounts exit, while host-side launcher logs (`~/.local/share/safebox/safebox-engine.log`, `0600`) remain on the host user account for diagnostics.
5. **AppArmor User Namespace Restrictions (Ubuntu 24.04+):** If `kernel.apparmor_restrict_unprivileged_userns=1` blocks unprivileged user namespaces, `bwrap` requires distribution AppArmor allowance, and Multi-UID `--experimental-sudo` (`unshare(CLONE_NEWUSER)` in `safebox-core`) automatically falls back to the single-UID wrapper unless the optional source-repo compatibility draft `debian/apparmor/safebox-core` (`flags=(unconfined)` with `userns,`) is manually installed. Note that `flags=(unconfined)` is strictly a userns compatibility allowance, not mandatory AppArmor confinement of `safebox-core`.
6. **Clipboard Bridge (`TextClipboardBridge`):** Disabled (`off`) by default. When enabled in `guest_to_host` or `bidirectional` mode, guest text is sanitized to strip NUL bytes, ANSI/OSC escape sequences, and BiDi override characters before writing to the host clipboard, and `XAUTHORITY` is cleared when unset. Enabling `host_to_guest` or `bidirectional` still allows guest applications to read newly copied host text; keep clipboard sharing `off` when handling sensitive host passwords.
6. **Cgroup v2 Telemetry & Enforcement Requirement:** `safebox-core` enforces resource limits fail-closed via `systemd-run --user --scope` (`exit 107` if unavailable). Live memory/CPU telemetry requires readable cgroup v2 `memory.current` and `cpu.stat` (`0::` hierarchy); when missing, SafeBox surfaces an explicit `cgroup_error` instead of fabricating `0%` or `0 MiB`.
7. **Classic Snap Confinement:** Snap packages use `confinement: classic` by necessity because nested `bwrap` user namespaces, `systemd-run`, and `pkexec safebox-setup` cannot run cleanly under strict Snap confinement.
8. **Watchdog & Emergency Stop:** `safebox-core` never silently auto-kills an unresponsive session; the GUI applies 2-strike hysteresis (`15s` engine / `20s` desktop) and lets the user invoke `safebox-core stop`, which verifies `/proc/<pid>` identity (`starttime`, executable, `cmdline`, `safebox-app.scope`) before `SIGTERM` -> `SIGKILL` escalation.
9. **Scoped WebKitGTK / Epiphany Inner-Sandbox Exception:** In `usr/share/safebox/guest-init`, SafeBox creates wrapper scripts strictly at `/home/safebox/.local/bin/epiphany` and `/home/safebox/.local/bin/epiphany-browser` that set `WEBKIT_DISABLE_SANDBOX_THIS_IS_DANGEROUS=1` and `WEBKIT_DISABLE_DMABUF_RENDERER=1` solely for Epiphany. Neither variable is exported globally to the guest desktop session or other applications. WebKitGTK's inner sandbox attempts nested namespace creation (`bwrap` / `unshare` / `clone(CLONE_NEW*)`), which SafeBox's outer Seccomp BPF policy deliberately blocks, and DMA-BUF rendering requires host GPU nodes (`/dev/dri`) that SafeBox never exposes. Re-enabling WebKitGTK's inner sandbox would require weakening the outer Seccomp BPF filter or `NoNewPrivs`, which is unacceptable. Outer Bubblewrap namespaces, `NoNewPrivs`, Seccomp BPF, and cgroup v2 limits remain enforced for all Epiphany processes.
