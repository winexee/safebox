# SafeBox Architecture & Developer Guide

## 1. Component Overview (Polyglot Architecture)

- **`crates/safebox-core`** (**Rust**, zero external crates): Compiled native engine binary (`safebox-core`). Handles CLI validation (`--rootfs` / `--share-dir` overrides included), RootFS completeness (`exit 105`), exclusive per-user `flock` (`exit 106`), signal-safe RAII `RuntimeGuard` cleanup, `/proc` & `/sys` & `/etc` mock generation, `Xephyr -nolisten tcp` lifecycle, pure-Rust cBPF Seccomp bytecode generation (`seccomp.rs`), the internal `--exec-bwrap` FD bridge (FD `7` seccomp, FD `8` `--info-fd`), `safebox-state.json` session tracking, the `status --json` contract, and `systemd-run --user --scope` fail-closed execution (`exit 107`).
- **`crates/safebox-setup`** (**Rust**, zero external crates): Compiled root-only atomic RootFS builder (`safebox-setup`). Restricts `--distro` to `noble`/`jammy`, validates flags strictly, acquires a nonblocking setup flock, enforces root permissions, installs missing host dependencies (`debootstrap`, `bubblewrap`, `xserver-xephyr`), sets up Ubuntu 24.04 (`noble`) + Cinnamon packages in chroot, and uses an RAII `SetupGuard` (`Drop`) to safely unmount bind mounts (`/proc`, `/dev`, `/sys`) and restore `.old` backups on interruption or failure.
- Network access, host audio sockets, and the writable shared folder are disabled by default in both CLI and GUI.
- **`usr/bin/safebox`** (**Bash**): Wrapper launcher setting `NO_AT_BRIDGE=1` and launching `safebox_gui.py`.
- **`usr/share/safebox/safebox_gui.py`** (**Python / GTK3**): GTK3 Control Center (`SafeBoxGUI`). Resolves `safebox-core` and `safebox-setup` across `$SNAP`, local repo (`usr/bin` or `target/{release,debug}`), and `/usr/bin`; queries `safebox-core status --json` for status/sysinfo/diagnostics; manages limits/permissions and runs `test` / `test ultra`.
- **`usr/share/safebox/guest-init`** (**Bash**): Entrypoint executed inside `bwrap` as UID/GID `1000` (`safebox`). Sets up ephemeral `/home/safebox`, `.desktop` launchers, GTK2/3 themes, a tracked mock system D-Bus daemon (`--fork --print-pid` + cleanup trap), applies `dconf` settings inside `dbus-run-session`, and runs `cinnamon-session --session cinnamon2d`.
- **`usr/share/safebox/safebox-guest-blocker`** (**Bash**): Bind-mounted over `/home/safebox/.local/bin/safebox` inside the guest to prevent nested invocation.

---

## 2. Execution & Telemetry Flow

```
safebox
  └─> safebox_gui.py
        ├─ status / diagnostics <── JSON ── safebox-core status --json
        ├─ (if RootFS missing: exit 105) ─> pkexec safebox-setup --yes ─> /var/lib/safebox/rootfs
        └─> safebox-core <RAM_GB> <CPU_CORES> <RES> <SHARE> <AUDIO> <NET> [SECCOMP]
              ├─ Per-user runtime dir ($XDG_RUNTIME_DIR/safebox): lock, pid, state.json, bwrap.json, seccomp.bpf
              ├─ Xephyr :<d> -nolisten tcp -screen <RES> -extension MIT-SHM
              ├─ Pure-Rust cBPF ─> safebox-seccomp.bpf
              └─ taskset -c 0-<N> systemd-run --user --scope --unit=safebox-app.scope
                   └─ safebox-core --exec-bwrap (dup2 FD 7 & FD 8)
                        └─ bwrap (user,pid,uts,ipc,cgroup[,net]) --ro-bind rootfs / --seccomp 7 --info-fd 8
                             └─ guest-init ─> mock system dbus ─> dbus-run-session ─> cinnamon2d
```

---

## 3. Exit Codes (`safebox-core`)

| Code | Meaning |
|------|---------|
| `0` | Normal shutdown (including closing the Xephyr window cleanly) |
| `101` | No free X11 display (`:10`–`:99`) available |
| `102` | `Xephyr` or `bwrap` binary missing, or Xephyr failed/timed out on startup |
| `103` | Required file/directory missing under `SHARE_DIR` |
| `104` | Required file missing under `guest-etc/` |
| `105` | RootFS missing or incomplete (`<ROOTFS>/.safebox-rootfs-complete`) |
| `106` | Another SafeBox session already holds `safebox.lock` |
| `107` | Cgroup v2 / `systemd-run` enforcement failed (fail-closed) |
| `108` | Invalid CLI argument or flag (RAM, CPU, resolution, boolean flag) |
| `109` | Seccomp BPF filter generation failed while `SECCOMP=1` |

---

## 4. Automated Testing & Build Verification

```bash
cargo fmt --check
cargo clippy --all-targets -- -D warnings
cargo test --workspace
cargo build --release --offline --locked --workspace
shellcheck --severity=style usr/bin/safebox usr/share/safebox/guest-init usr/share/safebox/safebox-guest-blocker
python3 -m unittest discover -s tests -v
```
