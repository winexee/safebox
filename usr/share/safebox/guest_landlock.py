#!/usr/bin/env python3
# -*- coding: utf-8 -*-
"""Guest-side Landlock LSM (ABI v1-v4) and PR_SET_DUMPABLE=0 launcher wrapper.

Runs inside the Bubblewrap sandbox using the guest's Python 3 + libc via ctypes
(no host glibc binary dependency) right before exec'ing the desktop session.
"""

import ctypes
import errno
import os
import struct
import sys

# Linux syscall numbers (identical on x86_64 and aarch64; asm-generic/unistd.h)
SYS_LANDLOCK_CREATE_RULESET = 444
SYS_LANDLOCK_ADD_RULE = 445
SYS_LANDLOCK_RESTRICT_SELF = 446

LANDLOCK_CREATE_RULESET_VERSION = 1
LANDLOCK_RULE_PATH_BENEATH = 1
LANDLOCK_RULE_NET_PORT = 2

PR_SET_DUMPABLE = 4
PR_SET_NO_NEW_PRIVS = 38

# Landlock FS access rights (ABI v1-v3; v5 IOCTL_DEV intentionally omitted)
LANDLOCK_ACCESS_FS_EXECUTE = 1 << 0
LANDLOCK_ACCESS_FS_WRITE_FILE = 1 << 1
LANDLOCK_ACCESS_FS_READ_FILE = 1 << 2
LANDLOCK_ACCESS_FS_READ_DIR = 1 << 3
LANDLOCK_ACCESS_FS_REMOVE_DIR = 1 << 4
LANDLOCK_ACCESS_FS_REMOVE_FILE = 1 << 5
LANDLOCK_ACCESS_FS_MAKE_CHAR = 1 << 6
LANDLOCK_ACCESS_FS_MAKE_DIR = 1 << 7
LANDLOCK_ACCESS_FS_MAKE_REG = 1 << 8
LANDLOCK_ACCESS_FS_MAKE_SOCK = 1 << 9
LANDLOCK_ACCESS_FS_MAKE_FIFO = 1 << 10
LANDLOCK_ACCESS_FS_MAKE_BLOCK = 1 << 11
LANDLOCK_ACCESS_FS_MAKE_SYM = 1 << 12
LANDLOCK_ACCESS_FS_REFER = 1 << 13     # ABI v2 (Linux 5.19+)
LANDLOCK_ACCESS_FS_TRUNCATE = 1 << 14  # ABI v3 (Linux 6.2+)

LANDLOCK_FS_V1_MASK = 0x1FFF

# Landlock Network access rights (ABI v4, Linux 6.7+)
LANDLOCK_ACCESS_NET_BIND_TCP = 1 << 0
LANDLOCK_ACCESS_NET_CONNECT_TCP = 1 << 1
LANDLOCK_NET_V4_MASK = LANDLOCK_ACCESS_NET_BIND_TCP | LANDLOCK_ACCESS_NET_CONNECT_TCP

O_PATH = getattr(os, "O_PATH", 0o10000000)
O_CLOEXEC = getattr(os, "O_CLOEXEC", 0o2000000)


LANDLOCK_PATH_BENEATH_FMT = "=Qi"  # 12 bytes packed: u64 allowed_access, i32 parent_fd
LANDLOCK_PATH_BENEATH_SIZE = struct.calcsize(LANDLOCK_PATH_BENEATH_FMT)


class LandlockRulesetAttrV1(ctypes.Structure):
    _fields_ = [("handled_access_fs", ctypes.c_uint64)]


class LandlockRulesetAttrV4(ctypes.Structure):
    _fields_ = [
        ("handled_access_fs", ctypes.c_uint64),
        ("handled_access_net", ctypes.c_uint64),
    ]


def _load_libc():
    libc = ctypes.CDLL(None, use_errno=True)
    libc.syscall.restype = ctypes.c_long
    libc.prctl.argtypes = [
        ctypes.c_int,
        ctypes.c_ulong,
        ctypes.c_ulong,
        ctypes.c_ulong,
        ctypes.c_ulong,
    ]
    libc.prctl.restype = ctypes.c_int
    return libc


def detect_landlock_abi(libc=None):
    """Return supported Landlock ABI version (>=1), or None if unsupported."""
    if libc is None:
        libc = _load_libc()
    ctypes.set_errno(0)
    abi = libc.syscall(
        ctypes.c_long(SYS_LANDLOCK_CREATE_RULESET),
        ctypes.c_void_p(0),
        ctypes.c_size_t(0),
        ctypes.c_uint32(LANDLOCK_CREATE_RULESET_VERSION),
    )
    if abi < 1:
        return None
    return int(abi)


def handled_fs_mask_for_abi(abi):
    """Return ABI-appropriate handled_access_fs bitmask (v1..v3, without v5 IOCTL_DEV)."""
    mask = LANDLOCK_FS_V1_MASK
    if abi >= 2:
        mask |= LANDLOCK_ACCESS_FS_REFER
    if abi >= 3:
        mask |= LANDLOCK_ACCESS_FS_TRUNCATE
    return mask


def apply_non_dumpable(libc=None):
    """Set PR_SET_DUMPABLE=0 on the pre-exec wrapper process.

    Note: Linux resets dumpable to SUID_DUMP_USER (1) on execve() of readable
    non-setuid binaries; post-exec core dump protection is enforced by
    RLIMIT_CORE=0 and ptrace protection by PID namespace + Seccomp.
    """
    if libc is None:
        libc = _load_libc()
    ctypes.set_errno(0)
    rc = libc.prctl(PR_SET_DUMPABLE, 0, 0, 0, 0)
    if rc != 0:
        err = ctypes.get_errno()
        sys.stderr.write(
            f"[UYARI] PR_SET_DUMPABLE=0 ayarlanamadı (errno={err}).\n"
        )
        return False
    sys.stderr.write(
        "[BİLGİ] Exec öncesi PR_SET_DUMPABLE=0 etkinleştirildi (exec sonrası: RLIMIT_CORE=0 + PID ns + Seccomp).\n"
    )
    return True


def _add_path_rule(libc, ruleset_fd, path, allowed_access):
    if not path or not os.path.exists(path):
        return False
    fd = -1
    try:
        fd = os.open(path, O_PATH | O_CLOEXEC)
    except OSError:
        return False
    try:
        attr_buf = ctypes.create_string_buffer(
            struct.pack(LANDLOCK_PATH_BENEATH_FMT, allowed_access, fd),
            LANDLOCK_PATH_BENEATH_SIZE,
        )
        ctypes.set_errno(0)
        rc = libc.syscall(
            ctypes.c_long(SYS_LANDLOCK_ADD_RULE),
            ctypes.c_int(ruleset_fd),
            ctypes.c_int(LANDLOCK_RULE_PATH_BENEATH),
            attr_buf,
            ctypes.c_uint32(0),
        )
        return rc == 0
    finally:
        if fd >= 0:
            try:
                os.close(fd)
            except OSError:
                pass


def apply_landlock(
    *,
    writable_rootfs=False,
    experimental_sudo=False,
    block_tcp=False,
    custom_only=False,
    extra_ro_paths=(),
    extra_rw_paths=(),
    libc=None,
):
    """Apply Landlock LSM ruleset to current process with graceful fallback.

    Returns (applied: bool, abi: int | None, status: str).
    """
    if libc is None:
        libc = _load_libc()

    abi = detect_landlock_abi(libc)
    if abi is None:
        err = ctypes.get_errno()
        if err in (errno.ENOSYS, errno.EOPNOTSUPP, 0):
            sys.stderr.write("[WATCHDOG] Landlock desteklenmiyor, atlandi\n")
        else:
            sys.stderr.write(
                f"[WATCHDOG] Landlock desteklenmiyor, atlandi (errno={err})\n"
            )
        return False, None, "unsupported"

    apply_fs = not experimental_sudo
    apply_net = bool(block_tcp and abi >= 4)

    if experimental_sudo:
        sys.stderr.write(
            "[WATCHDOG] Deneysel sudo etkin olduğu için Landlock dosya sistemi kilidi atlandı (apt/dpkg uyumluluğu).\n"
        )

    if not apply_fs and not apply_net:
        return False, abi, "skipped_sudo"

    handled_fs = handled_fs_mask_for_abi(abi) if apply_fs else 0
    handled_net = LANDLOCK_NET_V4_MASK if apply_net else 0

    if apply_net:
        attr = LandlockRulesetAttrV4(
            handled_access_fs=handled_fs,
            handled_access_net=handled_net,
        )
        attr_size = ctypes.sizeof(LandlockRulesetAttrV4)
    else:
        attr = LandlockRulesetAttrV1(handled_access_fs=handled_fs)
        attr_size = ctypes.sizeof(LandlockRulesetAttrV1)

    ctypes.set_errno(0)
    ruleset_fd = int(
        libc.syscall(
            ctypes.c_long(SYS_LANDLOCK_CREATE_RULESET),
            ctypes.byref(attr),
            ctypes.c_size_t(attr_size),
            ctypes.c_uint32(0),
        )
    )
    if ruleset_fd < 0:
        err = ctypes.get_errno()
        sys.stderr.write(
            f"[WATCHDOG] Landlock kural kümesi oluşturulamadı, atlandi (errno={err})\n"
        )
        return False, abi, "create_failed"

    try:
        if apply_fs:
            ro_exec_mask = (
                LANDLOCK_ACCESS_FS_EXECUTE
                | LANDLOCK_ACCESS_FS_READ_FILE
                | LANDLOCK_ACCESS_FS_READ_DIR
            ) & handled_fs
            rw_mask = handled_fs
            dev_mask = (
                LANDLOCK_ACCESS_FS_READ_FILE
                | LANDLOCK_ACCESS_FS_WRITE_FILE
                | LANDLOCK_ACCESS_FS_READ_DIR
                | (LANDLOCK_ACCESS_FS_TRUNCATE if abi >= 3 else 0)
            ) & handled_fs

            if custom_only:
                ro_paths = list(extra_ro_paths)
                rw_paths = list(extra_rw_paths)
                dev_paths = []
            else:
                home = os.environ.get("HOME") or "/home/safebox"
                xdg_rt = os.environ.get("XDG_RUNTIME_DIR") or "/run/user/1000"
                overlay_dirs = (
                    "/etc",
                    "/usr",
                    "/var",
                    "/lib",
                    "/lib64",
                    "/bin",
                    "/sbin",
                    "/opt",
                )
                if writable_rootfs:
                    ro_paths = ["/lib32", "/proc", "/sys", *extra_ro_paths]
                    rw_paths = [
                        *overlay_dirs,
                        home,
                        "/tmp",
                        "/var/tmp",
                        xdg_rt,
                        "/run",
                        os.path.join(home, "Paylasim"),
                        os.path.join(home, "Karantina-Cikis"),
                        *extra_rw_paths,
                    ]
                else:
                    ro_paths = [
                        "/usr",
                        "/lib",
                        "/lib32",
                        "/lib64",
                        "/bin",
                        "/sbin",
                        "/opt",
                        "/etc",
                        "/var",
                        "/proc",
                        "/sys",
                        *extra_ro_paths,
                    ]
                    rw_paths = [
                        home,
                        "/tmp",
                        "/var/tmp",
                        xdg_rt,
                        "/run",
                        os.path.join(home, "Paylasim"),
                        os.path.join(home, "Karantina-Cikis"),
                        *extra_rw_paths,
                    ]
                dev_paths = ["/dev"]

            seen = set()
            for p in ro_paths:
                if p and p not in seen:
                    seen.add(p)
                    _add_path_rule(libc, ruleset_fd, p, ro_exec_mask)
            for p in rw_paths:
                if p and p not in seen:
                    seen.add(p)
                    _add_path_rule(libc, ruleset_fd, p, rw_mask)
            for p in dev_paths:
                if p and p not in seen:
                    seen.add(p)
                    _add_path_rule(libc, ruleset_fd, p, dev_mask)

        # PR_SET_NO_NEW_PRIVS is required before landlock_restrict_self.
        ctypes.set_errno(0)
        if libc.prctl(PR_SET_NO_NEW_PRIVS, 1, 0, 0, 0) != 0:
            err = ctypes.get_errno()
            sys.stderr.write(
                f"[WATCHDOG] Landlock için PR_SET_NO_NEW_PRIVS ayarlanamadı, atlandi (errno={err})\n"
            )
            return False, abi, "nnp_failed"

        ctypes.set_errno(0)
        if (
            libc.syscall(
                ctypes.c_long(SYS_LANDLOCK_RESTRICT_SELF),
                ctypes.c_int(ruleset_fd),
                ctypes.c_uint32(0),
            )
            != 0
        ):
            err = ctypes.get_errno()
            sys.stderr.write(
                f"[WATCHDOG] Landlock uygulanamadı, atlandi (errno={err})\n"
            )
            return False, abi, "restrict_failed"
    finally:
        try:
            os.close(ruleset_fd)
        except OSError:
            pass

    sys.stderr.write(
        f"[WATCHDOG] Landlock LSM etkinleştirildi (ABI v{abi}, fs={'on' if apply_fs else 'off'}, tcp_block={'on' if apply_net else 'off'}).\n"
    )
    return True, abi, "active"


def _parse_args(argv):
    opts = {
        "landlock": False,
        "non_dumpable": False,
        "writable_rootfs": False,
        "experimental_sudo": False,
        "block_tcp": False,
        "custom_only": False,
        "ro_paths": [],
        "rw_paths": [],
        "cmd": [],
    }
    i = 0
    while i < len(argv):
        arg = argv[i]
        if arg == "--":
            opts["cmd"] = argv[i + 1 :]
            break
        if arg == "--landlock":
            opts["landlock"] = True
        elif arg == "--non-dumpable":
            opts["non_dumpable"] = True
        elif arg == "--writable-rootfs":
            opts["writable_rootfs"] = True
        elif arg == "--experimental-sudo":
            opts["experimental_sudo"] = True
        elif arg == "--block-tcp":
            opts["block_tcp"] = True
        elif arg == "--custom-only":
            opts["custom_only"] = True
        elif arg == "--ro-path" and i + 1 < len(argv):
            i += 1
            opts["ro_paths"].append(argv[i])
        elif arg == "--rw-path" and i + 1 < len(argv):
            i += 1
            opts["rw_paths"].append(argv[i])
        else:
            opts["cmd"] = argv[i:]
            break
        i += 1
    return opts


def main(argv=None):
    opts = _parse_args(sys.argv[1:] if argv is None else argv)
    libc = _load_libc()
    if opts["landlock"]:
        apply_landlock(
            writable_rootfs=opts["writable_rootfs"],
            experimental_sudo=opts["experimental_sudo"],
            block_tcp=opts["block_tcp"],
            custom_only=opts["custom_only"],
            extra_ro_paths=opts["ro_paths"],
            extra_rw_paths=opts["rw_paths"],
            libc=libc,
        )
    if opts["non_dumpable"]:
        apply_non_dumpable(libc=libc)
    cmd = opts["cmd"]
    if not cmd:
        return 0
    os.execvp(cmd[0], cmd)


if __name__ == "__main__":
    sys.exit(main())
