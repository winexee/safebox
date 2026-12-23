# SafeBox Architecture & Developer Guide (v2.2.0)

## 1. Component Overview (Polyglot Architecture)

SafeBox splits security enforcement, system provisioning, desktop UX, and guest session bootstrapping across three languages matched to their roles:

### Core Engine & Provisioning (`Rust`, zero external crates)

Both binaries compile completely offline (`--offline --locked`, Rust `1.82+` MSRV) against `libc` using no external Cargo dependencies:

- **`crates/safebox-core/src/`**:
  - `main.rs` — CLI entry point and help/dispatch layer (`run`, `status`, `stop`, `--exec-bwrap`).
  - `config.rs` — Strict CLI validation, `SandboxMode` (`host` / `rootfs`), `DesktopEnvironment` (`auto`, `openbox`, `icewm`, `xfce`; legacy `cinnamon`/`cinnamon2d` mapped to `xfce`), `MultiUidSpec` & `/etc/subuid`–`/etc/subgid` parser (`parse_subid_range`, `detect_multi_uid_support`), path resolution (`RuntimePaths`), and RootFS marker checks (`exit 105`).
  - `mounts.rs` — Host Read-Only bind construction (`append_host_system_bind`, sensitive `/etc` and `/run` exclusions, symlink escape checks), RootFS mounts (rejecting arbitrary `/etc` and `~/SafeBox-Paylasim` symlinks while allowing standard internal `os-release`/`resolv.conf` symlinks), unconditional `--cap-drop ALL`, single-UID `--unshare-all --unshare-user` (`--share-net` when `NET=1`, `--disable-userns --assert-userns-disabled` when supported), Multi-UID pre-created userns layout (`--tmp-overlay /` with `--experimental-writable`), per-session `XAUTHORITY` read-only bind (`/run/user/1000/Xauthority`), and dynamic CPU affinity selection (`resolve_cpu_affinity` via `/proc/self/status` `Cpus_allowed_list`).
  - `seccomp.rs` — Pure-Rust classic BPF (`cBPF`) generator for `x86_64` and `aarch64` (`-EPERM` syscall denylist including `personality`/`pidfd_getfd`/`kcmp`/clock/NUMA/hostname calls, `socket()` domain allowlist `AF_UNIX`/`AF_INET`/`AF_INET6`/`AF_NETLINK`, `clone` namespace-flag filtering, `clone3 -> ENOSYS`, `SECCOMP_RET_KILL_PROCESS` on architecture mismatch), secure `0600` `O_NOFOLLOW` BPF output, plus built-in BPF simulator and live `bwrap` enforcement tests.
  - `import_file.rs` — `--import-file` validation (`symlink_metadata` + `O_NONBLOCK | O_NOFOLLOW`), `256 MiB` limit + `16 MiB` disk headroom check, `(dev, ino)` & bounded copy/post-copy size TOCTOU verification, `0600` temp staging (`.safebox-imported-file.tmp`) finalized to `0400` (`fchmod`) `safebox-imported-file`, `--ro-bind` at `/home/safebox/Imported/<filename>`, and full cleanup on failure/exit.
  - `lifecycle.rs` — Strict `0700` log/runtime dir setup (leaving `$XDG_RUNTIME_DIR` parent untouched), `0600` `O_NOFOLLOW` `safebox-engine.log` & runtime artifacts, embedded `rootfs.squashfs` mounting (`fuse3`/`squashfuse` with `fusermount3 -u` cleanup and `unsquashfs` fallback requiring `~2.2 GiB` free space and non-symlink cache dirs), non-setuid `bwrap` validation (`< 0.12.0` warning), per-session `0600` `Xauthority` (`MIT-MAGIC-COOKIE-1`, `safebox-sandbox` + `FamilyWild` without leaking host hostname) generation for `Xephyr -auth -tst` and `xlsclients`, per-user exclusive `flock` (`exit 106`), `RuntimeGuard` RAII cleanup, `Xephyr -nolisten tcp -noreset -tst` startup/ownership cleanup and normal user-close handling, `dbus-daemon` preflight and exit `127` missing-tool reporting, structured stderr classification (`[INFO]`/`[WARN]`/`[ERROR]`), `systemd-run --user --scope` fail-closed launcher (`MemoryMax`, `MemorySwapMax=0`, `TasksMax=1536`, `CPUQuota`, `exit 107`), `--exec-bwrap` FD bridge (`FD 7` seccomp BPF, `FD 8` `--info-fd`, plus Multi-UID `fork`+`unshare(CLONE_NEWUSER)`+`newuidmap`/`newgidmap` with `PR_SET_PDEATHSIG`, helper timeouts, and setup-only single-UID fallback), watchdog heartbeat monitor, and Emergency Kill Switch (`stop_active_sandbox`).
  - `telemetry.rs` — Secure `0600` `safebox-state.json` writer, single-read zero-`Vec` `/proc/<pid>/stat` identity verification (executable, `starttime`, `cmdline`, scope membership), `cgroup v2` (`memory.current`, `cpu.stat`) reader with explicit `cgroup_error` diagnostics, watchdog state classification, and fail-closed `status --json` payload builder.
  - `mock.rs` & `sys.rs` — Minimal `0700`/`0600` `/proc`, `/sys`, and `/etc` mock hardware generators (reading `/proc/sys/kernel/random/uuid` before `/dev/urandom`/`dbus-uuidgen` fallback) and `O_DIRECTORY | O_NOFOLLOW` / `O_NOFOLLOW | O_NONBLOCK` POSIX/libc wrappers (`uid == euid`, `(dev, ino)` TOCTOU verification, `fchmod`).
- **`crates/safebox-setup/src/main.rs`**:
  - Root-only RootFS builder (`--distro noble|jammy`, `--yes`, `--rootfs`).
  - Stage 1 `debootstrap --variant=minbase --components=main`, auto-install of missing host deps with `--no-install-recommends`, pre-install `/etc/dpkg/dpkg.cfg.d/01-safebox-nodoc` (excluding docs/man/info/groff/lintian and foreign locales while preserving `tr*`, `en*`, `C*`, `locale.alias`, `copyright`, and `/usr/share/i18n`), Stage 2 `apt-get update -qq -o Acquire::Languages=none` with minimal direct XFCE package set (`ROOTFS_DESKTOP_PACKAGES`: keeping `policykit-1-gnome`, `xfce4-session`, `xfce4-panel`, `xfwm4`, `xfdesktop4`, `xfce4-settings`, `xfce4-whiskermenu-plugin`, `thunar`, `xfce4-terminal`, `mousepad`, `xfce4-taskmanager`, `epiphany-browser`, `arc-theme`, `papirus-icon-theme`, `adwaita-icon-theme`, `dmz-cursor-theme`, `fonts-liberation`, `fonts-dejavu-core`, `librsvg2-common`, `x11-xserver-utils`, `dbus-x11`, `locales`, `xdg-utils`, `libgtk-3-0`, `gvfs`), and expanded cache/doc cleanup.
  - Per-component symlink inspection (`inspect_path_components_no_symlinks`) and expanded critical system path rejection, strict ownership (`uid == euid`) and non-writable permission checks (`mode & 0o022 == 0`), non-blocking exclusive `.safebox-setup.lock` (`0600`, `O_NOFOLLOW`, `flock`), upfront non-empty unmarked target & corrupted `.old` refusal, atomic `rootfs -> .old -> .tmp -> rootfs` swap preserving working RootFS on failure, reverse-order fail-closed submount unmount via `/proc/self/mountinfo`, validated `.old` rollback, and deterministic `SIGHUP`/`SIGINT`/`SIGTERM` cleanup.

### Desktop Control Center (`Python 3` / `GTK 4` + `Libadwaita >= 1.4`)

- **`usr/share/safebox/safebox_gui.py`**: GTK4/Libadwaita desktop UI (`Adw.NavigationSplitView`, Dark/Light/System theme sync defaulting to `Adw.ColorScheme.DEFAULT`, theme CSS tokens `@window_bg_color`/`@card_bg_color`/`@popover_bg_color` with transparent popover outer frame, TR/EN live localization, Overview status & profile badges, Live Resource Monitor, Session-only Permissions panel, Console & Diagnostics, Settings). Uses adaptive status polling (`10s` + stat-fingerprint skip when idle vs `2s` while active/busy) and runs queries/commands off the GTK main thread.
- **`usr/share/safebox/safebox_gui_state.py`**: Pure, `gi`-free helpers for allowlisted launcher settings (`XDG_CONFIG_HOME`), security profile definitions & active profile detection (`strict`, `balanced`, `dev`, `custom`), watchdog hysteresis (`2`-strike threshold), CPU sampling smoothing (`>= 0.75s` window) and memory formatting, `--import-file` symlink-safe (`islink` + `lstat`) preflight checks, and symmetric TR/EN translations.
- **`usr/share/safebox/safebox_diagnostics.py`**: Headless diagnostics runner powering the console `test` and `test ultra` verification suites.

### Launcher & Guest Entrypoint (`Bash`, `shellcheck --severity=style` clean)

- **`usr/bin/safebox`**: Wrapper launcher normalizing environment variables (including `NO_AT_BRIDGE=1` and `SNAP` library paths when packaged as a Snap) before launching `safebox_gui.py`.
- **`usr/share/safebox/guest-init`**: Container entrypoint executed inside `bwrap` as UID/GID `1000` (`safebox`). Exports `NO_AT_BRIDGE=1` alongside software rendering variables, prepares ephemeral `/home/safebox` with pure-Bash `.desktop` parsing, configures plain `openbox --sm-disable --startup` (solid background + optional panel/terminal fallback), writes modern lightweight XFCE defaults (`Arc-Dark`/`Papirus-Dark`, `safebox-wallpaper.png` backdrop (solid `#1e222a` fallback), single `48px` bottom opaque panel, `use_compositing = false`, `O|HMC`, Turkish `keyboard-layout.xml`, `gio` desktop launcher trust checksums), installs scoped `/home/safebox/.local/bin/{epiphany,epiphany-browser}` wrappers for `WEBKIT_DISABLE_SANDBOX_THIS_IS_DANGEROUS=1` and `WEBKIT_DISABLE_DMABUF_RENDERER=1` (never exported globally; see `SECURITY.md`), starts an isolated mock system D-Bus daemon (`--fork --print-pid` with `EXIT`/`INT`/`TERM` trap), and runs the session.
- **`usr/share/safebox/safebox-guest-blocker`**: Read-only stub mounted inside the guest over `~/.local/bin/safebox` to prevent nested invocation.

---

## 2. Operating Modes, Security Profiles & Runtime Flow

### Host Read-Only Mode vs. Isolated RootFS Mode

| Aspect | Instant Host Read-Only (`--mode host`, default) | Isolated RootFS (`--mode rootfs`) |
|--------|-------------------------------------------------|-----------------------------------|
| **Disk Footprint** | `0 MB` extra setup | Separate Ubuntu rootfs under `/var/lib/safebox/rootfs` |
| **System Libraries** | Selected host directories (`/usr`, `/bin`, `/lib*`, `/sbin`) mounted `--ro-bind` | Separate RootFS tree mounted `--ro-bind` |
| **Sensitive `/etc` & `/run`** | Private `/etc` allowlist (`guest-etc/hosts` always replaces `/etc/hosts`); `/etc/shadow`, `/etc/gshadow`, `/etc/sudoers`, `/etc/ssl/private` (`--tmpfs`) masked or omitted; `/etc/resolv.conf` only when `NET=1` | Isolated RootFS `/etc` and private `/run`; setup `/etc/resolv.conf` masked with `/dev/null` when `NET=0`; `/etc/resolv.conf` (and `/run/systemd/resolve` if present) bound when `NET=1` |
| **User Home (`/home`)** | Excluded; ephemeral per-session `/home/safebox` | Excluded; ephemeral per-session `/home/safebox` |
| **Writable Share (`~/SafeBox-Paylasim`)** | Disabled (`0`) by design | Optional (`SHARE=1`, off by default) |
| **Desktops** | `auto` (Openbox -> IceWM -> XFCE), or explicit selection | `xfce` (default) or installed session |

### Session-Only Security Profiles

Permissions (`seccomp`, `network`, `audio`, `shared_folder`) are **never** written to user settings (`~/.config/safebox/settings.json`):

- **`Strict`**: Isolated RootFS, `seccomp=true`, `network=false`, `audio=false`, `shared_folder=false`.
- **`Balanced`**: Instant Host Read-Only, `seccomp=true`, `network=false`, `audio=false`, `shared_folder=false`.
- **`Dev`**: Isolated RootFS, `seccomp=true`, `network=true`, `audio=false`, `shared_folder=true`.
- **`Custom`**: Shown automatically whenever individual permission switches deviate from the presets above.

### Execution & Telemetry Pipeline

```
safebox
  └─> safebox_gui.py (GTK4 / Libadwaita, non-blocking background polling)
        ├─ Telemetry & Watchdog <── JSON ── safebox-core status --json
        ├─ Optional Setup (exit 105) ─> pkexec <resolved safebox-setup> --yes ─> /var/lib/safebox/rootfs
        ├─ Emergency Kill Switch ─────> safebox-core stop (flock + verified PID SIGTERM/SIGKILL)
        └─ Launch ────────────────────> safebox-core [--mode host|rootfs] [--desktop ...] [--import-file ...]
              ├─ Log dir (~/.local/share/safebox, 0700): safebox-engine.log (0600, O_NOFOLLOW), mock_* (0700/0600)
              ├─ Runtime dir ($XDG_RUNTIME_DIR/safebox, 0700; parent untouched):
              │    safebox.lock, safebox-stop.lock, safebox-core.pid, safebox-state.json,
              │    safebox-bwrap.json, Xauthority, safebox-heartbeat, safebox-desktop-heartbeat, xephyr-closed (all 0600),
              │    .safebox-imported-file.tmp (0600) -> safebox-imported-file (0400, fchmod), rootfs-mnt/ (squashfuse)
              ├─ Xephyr :<d> -auth $XDG_RUNTIME_DIR/safebox/Xauthority -nolisten tcp -noreset -screen <RES> -extension MIT-SHM
              ├─ Pure-Rust cBPF (SECCOMP_RET_KILL_PROCESS on arch mismatch) ─> safebox-seccomp.bpf (0600, FD 7)
              └─ taskset -c <allowed_list> systemd-run --user --scope --unit=safebox-app.scope
                   (-p MemoryMax=<G> -p MemorySwapMax=0 -p TasksMax=1536 -p CPUQuota=<Q>%)
                   └─ safebox-core --exec-bwrap (dup2 FD 7 seccomp, FD 8 info-fd)
                        └─ bwrap --unshare-all [--share-net] --unshare-cgroup-try --seccomp 7 --info-fd 8
                             └─ guest-init ─> mock system dbus ─> dbus-run-session ─> guest desktop
```

### Watchdog, Emergency Stop & Live Resource Telemetry

- **Watchdog**: `safebox-core` updates `safebox-heartbeat` (`0600`) every 2s and probes Xephyr/desktop activity (`safebox-desktop-heartbeat`, `0600`). Thresholds: engine stale `>= 15s` (`engine_unresponsive`), desktop stale `>= 20s` (`desktop_unresponsive`), dead Xephyr (`xephyr_dead`), missing `bwrap` (`degraded`). The GUI applies a `2`-strike hysteresis before raising an alert and **never** auto-kills an active session silently; the user triggers **Recover / Force Stop** (`safebox-core stop`).
- **Emergency Kill Switch (`safebox-core stop`)**: Acquires an exclusive `safebox-stop.lock` (`0600`), verifies candidate PIDs against `/proc/<pid>/stat` `starttime`, executable name, `cmdline`, and `safebox-app.scope` cgroup membership (preventing PID-reuse mis-targeting), sends `SIGTERM` with `3s` wait and escalates to `SIGKILL` before cleaning runtime files.
- **Cgroup v2 Telemetry**: `status --json` reads `memory.current` and `cpu.stat` (`usage_usec`) from the `0::` cgroup v2 hierarchy of `safebox-app.scope`. If cgroup v2 files or controllers are unavailable, `cgroup_error` returns an explicit diagnostic reason instead of zeroing telemetry. The GUI smooths CPU% updates with a `>= 0.75s` minimum sampling window.

---

## 3. CLI Flags & Exit Codes (`safebox-core`)

### CLI Synopsis

```text
safebox-core [OPTIONS] [RAM_GB] [CPU_CORES] [RESOLUTION] [SHARE] [AUDIO] [NET] [SECCOMP]
safebox-core status [--json] [--rootfs <PATH>]
safebox-core stop
```

Supported flags: `--mode <host|rootfs>`, `--desktop <auto|openbox|icewm|xfce>` (legacy `cinnamon`/`cinnamon2d` maps to `xfce`), `--import-file <PATH>` (max `256 MiB`, requires `16 MiB` free headroom, `0600` temp -> `0400` staged copy mounted read-only at `/home/safebox/Imported/<filename>`), `--experimental-writable` (temporary OverlayFS layer in RootFS mode; uses in-memory `--tmp-overlay /` when paired with Multi-UID), `--experimental-sudo` (RootFS-only container `uid=0` with Multi-UID `newuidmap`/`newgidmap` + safe single-UID fallback), `--rootfs <PATH>`, `--share-dir <PATH>`, `-h`/`--help`, `-V`/`--version`.

### Exit Codes

| Code | Meaning |
|------|---------|
| `0` | Normal shutdown (including clean Xephyr close, `--help`/`--version`, or idle/completed `status`/`stop`) |
| `1` | Generic fatal runtime error, including `--import-file` validation/staging failures (`stage_import_file`), runtime/log directory/lock/mock/mount setup errors, symlinked/insecure runtime files on `status`/`stop`, or `stop` failure |
| `101` | No free X11 display (`:10`–`:99`) available |
| `102` | `Xephyr`, `bwrap`, or `taskset` missing, or `Xephyr` failed/timed out on startup or exited unexpectedly mid-session |
| `103` | Required file/directory missing under `SHARE_DIR` |
| `104` | Required file missing under `guest-etc/` |
| `105` | RootFS missing or incomplete (`<ROOTFS>/.safebox-rootfs-complete`) |
| `106` | Another SafeBox session already holds `safebox.lock` |
| `107` | Cgroup v2 / `systemd-run` enforcement failed or guest child exited non-zero (fail-closed) |
| `108` | Invalid CLI argument, unknown flag, or missing/empty `--import-file` CLI argument value (`parse_args`) |
| `109` | Seccomp BPF filter generation failed while `SECCOMP=1` |
| `130` / `143` | Interrupted via `SIGINT` (`130`) / `SIGTERM` (`143`) |

---

## 4. Packaging, Distros & Isolation Boundaries

- **Debian/Ubuntu (`debian/`)**: Builds both Rust workspace binaries offline (`cargo build --release --offline --locked --workspace`) enforcing `rustc >= 1.82.0` in `debian/rules`, installs GTK4/Libadwaita UI dependencies (`python3-gi`, `python3-gi-cairo`, `gir1.2-gtk-4.0`, `gir1.2-adw-1 (>= 1.4)`, `librsvg2-common`, `adwaita-icon-theme`, `gsettings-desktop-schemas`, `dbus-x11`, `dbus-daemon | dbus`, `fuse3`, `squashfuse | squashfs-tools`), and lists `debootstrap` under `Suggests` (since embedded `rootfs.squashfs` and Host RO mode do not require it and `safebox-setup` auto-installs missing `debootstrap` with `--no-install-recommends`). Supported natively on **Ubuntu 24.04+** (with `rustup` for `1.82+` MSRV) and **Debian 13 Trixie+** (`rustc 1.85.1`, `Adw 1.7.6`); **Ubuntu 22.04** (`Adw 1.1.7`) and **Debian 12 Bookworm** (`rustc 1.63`, `Adw 1.2.2`) lack native GUI/build deps.
- **Snap (`snap/snapcraft.yaml`)**: `core24` base with GTK4/Libadwaita stage packages (retaining `debootstrap`, `dbus-daemon`, `squashfuse`, and `squashfs-tools` in `stage-packages`, excluding `-scripts` from `prime`) and intentional `confinement: classic` so Bubblewrap namespaces, `systemd-run`, and `pkexec safebox-setup` can operate without AppArmor confinement conflicts.
- **Arch Linux (`packaging/arch/`)**: Official `[core]`/`[extra]` `PKGBUILD` (`x86_64`, with `'debootstrap'`, `'squashfuse'`, and `'squashfs-tools'` in `optdepends`, plus `'dbus'`, `librsvg`, `python-cairo`) and `update-checksum.sh` maintainer helper for pinned release SHA-256 verification.
- **Benchmarking (`scripts/benchmark/`)**: Reproducible, isolated, non-destructive disk (`bench_disk.sh`), RAM (`bench_ram.sh`), CPU (`bench_cpu.sh`), startup (`bench_startup.sh`), 8-scenario live session runner (`bench_session.py`), version comparator (`compare_versions.py`), and orchestrator (`run_all.sh`) compatible with Ubuntu 22.04/24.04. Personal paths (`/home/<user>`) are sanitized in all JSON/Markdown outputs. See [`scripts/benchmark/README.md`](../scripts/benchmark/README.md).
- **ARM64 (`aarch64`)**: Static CI cross-compilation (`aarch64-unknown-linux-gnu`) and `seccomp.rs` support are verified via `clippy` + release cross-builds; live ARM64 runtime has not been tested on hardware.
- **Threat Model & Container Boundaries**: SafeBox is a **Linux namespace + seccomp container sandbox**, **not** a hardware VM. See [`SECURITY.md`](../SECURITY.md) for isolation guarantees, shared-kernel boundaries, and known limitations.

---

## 5. Automated Testing & Build Verification

```bash
cargo fmt --check
cargo clippy --workspace --all-targets -- -D warnings
SAFEBOX_REQUIRE_SECCOMP_BWRAP=1 cargo test --workspace --offline --locked
cargo build --release --offline --locked --workspace
shellcheck --severity=style usr/bin/safebox usr/share/safebox/guest-init usr/share/safebox/safebox-guest-blocker scripts/build-rootfs.sh packaging/arch/update-checksum.sh scripts/benchmark/*.sh
shellcheck -s bash -e SC2034,SC2154,SC2164 packaging/arch/PKGBUILD
python3 -m py_compile usr/share/safebox/safebox_gui.py usr/share/safebox/safebox_gui_state.py usr/share/safebox/safebox_diagnostics.py tests/test_safebox.py tests/test_sandbox_integration.py tests/check_version_consistency.py tests/gui_smoke.py
python3 tests/check_version_consistency.py --tag v2.2.0
env -u DISPLAY -u WAYLAND_DISPLAY python3 -m unittest discover -s tests -v
NO_AT_BRIDGE=1 GSK_RENDERER=cairo xvfb-run -a -s "-screen 0 1280x800x24" dbus-run-session -- python3 tests/gui_smoke.py
```
