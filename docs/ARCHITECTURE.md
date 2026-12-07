# SafeBox Architecture & Developer Guide (v2.1.1)

## 1. Component Overview (Polyglot Architecture)

SafeBox splits security enforcement, system provisioning, desktop UX, and guest session bootstrapping across three languages matched to their roles:

### Core Engine & Provisioning (`Rust`, zero external crates)

Both binaries compile completely offline (`--offline --locked`) against `libc` using no external Cargo dependencies:

- **`crates/safebox-core/src/`**:
  - `main.rs` — CLI entry point and help/dispatch layer (`run`, `status`, `stop`, `--exec-bwrap`).
  - `config.rs` — Strict CLI validation, `SandboxMode` (`host` / `rootfs`), `DesktopEnvironment` (`auto`, `openbox`, `icewm`, `xfce`, `cinnamon`), path resolution (`RuntimePaths`), and RootFS marker checks (`exit 105`).
  - `mounts.rs` — Host Read-Only bind construction (`append_host_system_bind`, sensitive `/etc` and `/run` exclusions, symlink escape checks), RootFS mounts, `bwrap` command builder, and dynamic CPU affinity selection (`resolve_cpu_affinity` via `/proc/self/status` `Cpus_allowed_list`).
  - `seccomp.rs` — Pure-Rust classic BPF (`cBPF`) generator for `x86_64` and `aarch64` (`-EPERM` syscall denylist, `clone` namespace-flag filtering, `clone3 -> ENOSYS`), plus built-in BPF simulator and live `bwrap` enforcement tests.
  - `import_file.rs` — `--import-file` validation (`O_NONBLOCK | O_NOFOLLOW`), `256 MiB` limit + `16 MiB` disk headroom check, private `0600` staging, and cleanup.
  - `lifecycle.rs` — Per-user exclusive `flock` (`exit 106`), `RuntimeGuard` RAII cleanup, `Xephyr -nolisten tcp` startup/ownership cleanup, `systemd-run --user --scope` fail-closed launcher (`exit 107`), `--exec-bwrap` FD bridge (`FD 7` seccomp BPF, `FD 8` `--info-fd`), watchdog heartbeat monitor, and Emergency Kill Switch (`stop_active_sandbox`).
  - `telemetry.rs` — `safebox-state.json` writer, `/proc/<pid>` identity verification (executable, `starttime`, `cmdline`, scope membership), `cgroup v2` (`memory.current`, `cpu.stat`) reader with explicit `cgroup_error` diagnostics, watchdog state classification, and `status --json` payload builder.
  - `mock.rs` & `sys.rs` — Minimal `/proc` & `/sys` mock hardware generators and direct POSIX/libc wrappers.
- **`crates/safebox-setup/src/main.rs`**:
  - Root-only RootFS builder (`--distro noble|jammy`, `--yes`, `--rootfs`).
  - Non-blocking lockfile protection, target directory safety guards (refuses critical system paths or non-empty unmarked directories), missing dependency installation via `apt-get`, `debootstrap`, chroot desktop setup, atomic swap, and RAII `SetupGuard` (`Drop`) rollback of `/proc`, `/sys`, `/dev` mounts and `.old` backups.

### Desktop Control Center (`Python 3` / `GTK 4` + `Libadwaita 1`)

- **`usr/share/safebox/safebox_gui.py`**: GTK4/Libadwaita desktop UI (`Adw.NavigationSplitView`, Dark/Light/System theme sync, TR/EN live localization, Overview status & profile badges, Live Resource Monitor, Session-only Permissions panel, Console & Diagnostics, Settings). Runs status polling and console commands off the GTK main thread.
- **`usr/share/safebox/safebox_gui_state.py`**: Pure, `gi`-free helpers for allowlisted launcher settings (`XDG_CONFIG_HOME`), security profile definitions & active profile detection (`strict`, `balanced`, `dev`, `custom`), watchdog hysteresis (`2`-strike threshold), CPU sampling smoothing (`>= 0.75s` window) and memory formatting, `--import-file` preflight checks, and symmetric TR/EN translations.
- **`usr/share/safebox/safebox_diagnostics.py`**: Headless diagnostics runner powering the console `test` and `test ultra` verification suites.

### Launcher & Guest Entrypoint (`Bash`, `shellcheck --severity=style` clean)

- **`usr/bin/safebox`**: Wrapper launcher normalizing environment variables (including `NO_AT_BRIDGE=1` and `SNAP` library paths when packaged as a Snap) before launching `safebox_gui.py`.
- **`usr/share/safebox/guest-init`**: Container entrypoint executed inside `bwrap` as UID/GID `1000` (`safebox`). Prepares ephemeral `/home/safebox`, Openbox/IceWM/XFCE/Cinnamon session selection (`--desktop auto|...`), isolated mock system D-Bus daemon (`--fork --print-pid` with `EXIT`/`INT`/`TERM` trap), and session startup.
- **`usr/share/safebox/safebox-guest-blocker`**: Read-only stub mounted inside the guest over `~/.local/bin/safebox` to prevent nested invocation.

---

## 2. Operating Modes, Security Profiles & Runtime Flow

### Host Read-Only Mode vs. Isolated RootFS Mode

| Aspect | Instant Host Read-Only (`--mode host`, default) | Isolated RootFS (`--mode rootfs`) |
|--------|-------------------------------------------------|-----------------------------------|
| **Disk Footprint** | `0 MB` extra setup | Separate Ubuntu rootfs under `/var/lib/safebox/rootfs` |
| **System Libraries** | Selected host directories (`/usr`, `/bin`, `/lib*`, `/sbin`) mounted `--ro-bind` | Separate RootFS tree mounted `--ro-bind` |
| **Sensitive `/etc` & `/run`** | Private `/etc` allowlist (`guest-etc/hosts` always replaces `/etc/hosts`); `/etc/shadow`, `/etc/gshadow`, `/etc/sudoers`, `/etc/ssl/private` (`--tmpfs`) masked or omitted; `/etc/resolv.conf` only when `NET=1` | Isolated RootFS `/etc` and private `/run`; setup `/etc/resolv.conf` masked when `NET=0`; only `/etc/resolv.conf` bound when `NET=1` |
| **User Home (`/home`)** | Excluded; ephemeral per-session `/home/safebox` | Excluded; ephemeral per-session `/home/safebox` |
| **Writable Share (`~/SafeBox-Paylasim`)** | Disabled (`0`) by design | Optional (`SHARE=1`, off by default) |
| **Desktops** | `auto` (Openbox -> IceWM -> XFCE -> Cinnamon), or explicit selection | `cinnamon` (`cinnamon2d`) or installed session |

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
              ├─ Runtime dir ($XDG_RUNTIME_DIR/safebox, 0700): safebox.lock, safebox-core.pid, safebox-state.json, safebox-bwrap.json, safebox-imported-file
              ├─ Xephyr :<d> -nolisten tcp -screen <RES> -extension MIT-SHM
              ├─ Pure-Rust cBPF ─> $XDG_RUNTIME_DIR/safebox/safebox-seccomp.bpf (temp file in 0700 runtime dir passed via FD 7, cleaned up by RuntimeGuard::cleanup())
              └─ taskset -c <allowed_list> systemd-run --user --scope --unit=safebox-app.scope
                   └─ safebox-core --exec-bwrap (dup2 FD 7 seccomp, FD 8 info-fd)
                        └─ bwrap --unshare-all [--share-net] --unshare-cgroup-try --seccomp 7 --info-fd 8
                             └─ guest-init ─> mock system dbus ─> dbus-run-session ─> guest desktop
```

### Watchdog, Emergency Stop & Live Resource Telemetry

- **Watchdog**: `safebox-core` updates `safebox-heartbeat` every 2s and probes Xephyr/desktop activity (`safebox-desktop-heartbeat`). Thresholds: engine stale `>= 15s` (`engine_unresponsive`), desktop stale `>= 20s` (`desktop_unresponsive`), dead Xephyr (`xephyr_dead`), missing `bwrap` (`degraded`). The GUI applies a `2`-strike hysteresis before raising an alert and **never** auto-kills an active session silently; the user triggers **Recover / Force Stop** (`safebox-core stop`).
- **Emergency Kill Switch (`safebox-core stop`)**: Acquires an exclusive `safebox-stop.lock`, verifies candidate PIDs against `/proc/<pid>/stat` `starttime`, executable name, `cmdline`, and `safebox-app.scope` cgroup membership (preventing PID-reuse mis-targeting), sends `SIGTERM` with `3s` wait and escalates to `SIGKILL` before cleaning runtime files.
- **Cgroup v2 Telemetry**: `status --json` reads `memory.current` and `cpu.stat` (`usage_usec`) from the `0::` cgroup v2 hierarchy of `safebox-app.scope`. If cgroup v2 files or controllers are unavailable, `cgroup_error` returns an explicit diagnostic reason instead of zeroing telemetry. The GUI smooths CPU% updates with a `>= 0.75s` minimum sampling window.

---

## 3. CLI Flags & Exit Codes (`safebox-core`)

### CLI Synopsis

```text
safebox-core [OPTIONS] [RAM_GB] [CPU_CORES] [RESOLUTION] [SHARE] [AUDIO] [NET] [SECCOMP]
safebox-core status [--json] [--rootfs <PATH>]
safebox-core stop
```

Supported flags: `--mode <host|rootfs>`, `--desktop <auto|openbox|icewm|xfce|cinnamon>`, `--import-file <PATH>` (max `256 MiB`, requires `16 MiB` free headroom, mounted read-only at `/home/safebox/Imported/<filename>`), `--rootfs <PATH>`, `--share-dir <PATH>`, `-h`/`--help`, `-V`/`--version`.

### Exit Codes

| Code | Meaning |
|------|---------|
| `0` | Normal shutdown (including clean Xephyr close, `--help`/`--version`, or idle/completed `status`/`stop`) |
| `1` | Generic fatal runtime error, including `--import-file` validation/staging failures (`stage_import_file`), runtime directory/lock/mock/mount setup errors, or `stop` failure |
| `101` | No free X11 display (`:10`–`:99`) available |
| `102` | `Xephyr`, `bwrap`, or `taskset` missing, or `Xephyr` failed/timed out on startup or exited unexpectedly mid-session |
| `103` | Required file/directory missing under `SHARE_DIR` |
| `104` | Required file missing under `guest-etc/` |
| `105` | RootFS missing or incomplete (`<ROOTFS>/.safebox-rootfs-complete`) |
| `106` | Another SafeBox session already holds `safebox.lock` |
| `107` | Cgroup v2 / `systemd-run` enforcement failed (fail-closed) |
| `108` | Invalid CLI argument, unknown flag, or missing/empty `--import-file` CLI argument value (`parse_args`) |
| `109` | Seccomp BPF filter generation failed while `SECCOMP=1` |
| `130` / `143` | Interrupted via `SIGINT` (`130`) / `SIGTERM` (`143`) |

---

## 4. Packaging & Isolation Boundaries

- **Debian/Ubuntu (`debian/`)**: Builds both Rust workspace binaries offline (`cargo build --release --offline --locked --workspace`) and installs GTK4/Libadwaita UI dependencies (`python3-gi`, `gir1.2-gtk-4.0`, `gir1.2-adw-1`).
- **Snap (`snap/snapcraft.yaml`)**: `core24` base with GTK4/Libadwaita stage packages and intentional `confinement: classic` so Bubblewrap namespaces, `systemd-run`, and `pkexec safebox-setup` can operate without AppArmor confinement conflicts.
- **Arch Linux (`packaging/arch/`)**: Includes `PKGBUILD` and `update-checksum.sh` maintainer helper for pinned release SHA-256 verification.
- **Threat Model & Container Boundaries**: SafeBox is a **Linux namespace + seccomp container sandbox**, **not** a hardware VM. See [`SECURITY.md`](../SECURITY.md) for isolation guarantees, shared-kernel boundaries, and known limitations.

---

## 5. Automated Testing & Build Verification

```bash
cargo fmt --check
cargo clippy --workspace --all-targets -- -D warnings
SAFEBOX_REQUIRE_SECCOMP_BWRAP=1 cargo test --workspace
cargo build --release --offline --locked --workspace
shellcheck --severity=style usr/bin/safebox usr/share/safebox/guest-init usr/share/safebox/safebox-guest-blocker packaging/arch/update-checksum.sh
python3 -m py_compile usr/share/safebox/safebox_gui.py usr/share/safebox/safebox_gui_state.py usr/share/safebox/safebox_diagnostics.py tests/test_safebox.py tests/check_version_consistency.py tests/gui_smoke.py
python3 tests/check_version_consistency.py
env -u DISPLAY -u WAYLAND_DISPLAY python3 -m unittest discover -s tests -v
NO_AT_BRIDGE=1 GSK_RENDERER=cairo xvfb-run -a -s "-screen 0 1280x800x24" dbus-run-session -- python3 tests/gui_smoke.py
```
