#!/usr/bin/env python3
# -*- coding: utf-8 -*-
"""Real-environment sandbox integration tests for SafeBox."""

import json
import os
import shutil
import subprocess
import sys
import tempfile
import time
import unittest
from unittest import mock

REPO_ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
SHARE_DIR = os.path.join(REPO_ROOT, "usr", "share", "safebox")
if SHARE_DIR not in sys.path:
    sys.path.insert(0, SHARE_DIR)

import safebox_diagnostics
import safebox_gui
import safebox_gui_state


def find_rust_binary(name):
    for rel in (f"target/release/{name}", f"target/debug/{name}"):
        path = os.path.join(REPO_ROOT, rel)
        if os.path.isfile(path) and os.access(path, os.X_OK):
            return path
    return shutil.which(name)


def bwrap_userns_available():
    bwrap = shutil.which("bwrap")
    if not bwrap:
        return False, "bwrap binary missing"
    res = subprocess.run(
        [
            bwrap,
            "--unshare-user",
            "--ro-bind",
            "/",
            "/",
            "--dev",
            "/dev",
            "--proc",
            "/proc",
            bwrap,
            "--unshare-user",
            "--ro-bind",
            "/",
            "/",
            "--dev",
            "/dev",
            "--proc",
            "/proc",
            "/bin/true",
        ],
        capture_output=True,
        text=True,
    )
    if res.returncode == 0:
        return True, None
    reason = (res.stderr or res.stdout or f"exit {res.returncode}").strip()
    return False, f"nested user namespaces unavailable: {reason}"


def require_bwrap_or_skip(testcase):
    ok, reason = bwrap_userns_available()
    if ok:
        return
    if os.environ.get("SAFEBOX_REQUIRE_SECCOMP_BWRAP") == "1":
        testcase.fail(f"SAFEBOX_REQUIRE_SECCOMP_BWRAP=1 but bwrap unavailable: {reason}")
    testcase.skipTest(f"Bubblewrap user namespaces unavailable in this environment: {reason}")


def compile_mock_xephyr(dest_path):
    """Compile a native mock Xephyr binary supporting optional SIGTERM ignore and crash mode."""
    os.makedirs(os.path.dirname(dest_path), exist_ok=True)
    cc = shutil.which("gcc") or shutil.which("cc")
    if cc:
        c_src = dest_path + ".c"
        with open(c_src, "w", encoding="utf-8") as fh:
            fh.write(
                """
#include <signal.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/stat.h>
#include <unistd.h>

int main(int argc, char **argv) {
    if (argc > 1 && (strcmp(argv[1], "-help") == 0 || strcmp(argv[1], "--help") == 0)) {
        printf("-resizeable\\n");
        return 0;
    }
    const char *ign = getenv("MOCK_XEPHYR_IGNORE_TERM");
    if (ign && strcmp(ign, "1") == 0) {
        signal(SIGTERM, SIG_IGN);
    }
    if (argc > 1 && argv[1][0] == ':') {
        const char *disp = argv[1] + 1;
        char lock_path[256], sock_path[256];
        snprintf(lock_path, sizeof(lock_path), "/tmp/.X%s-lock", disp);
        snprintf(sock_path, sizeof(sock_path), "/tmp/.X11-unix/X%s", disp);
        mkdir("/tmp/.X11-unix", 0777);
        FILE *lf = fopen(lock_path, "w");
        if (lf) {
            fprintf(lf, "%d\\n", (int)getpid());
            fclose(lf);
        }
        FILE *sf = fopen(sock_path, "w");
        if (sf) {
            fclose(sf);
        }
    }
    const char *crash = getenv("MOCK_XEPHYR_CRASH");
    if (crash && strcmp(crash, "1") == 0) {
        fprintf(stderr, "mock Xephyr mid-session crash\\n");
        fflush(stderr);
        usleep(400000);
        return 23;
    }
    while (1) {
        usleep(100000);
    }
    return 0;
}
"""
            )
        subprocess.run([cc, "-O2", c_src, "-o", dest_path], check=True)
        os.unlink(c_src)
        return

    rustc = shutil.which("rustc") or os.path.expanduser("~/.cargo/bin/rustc")
    if not rustc or not os.path.isfile(rustc):
        raise RuntimeError("Neither gcc/cc nor rustc found to compile mock Xephyr")
    rs_src = dest_path + ".rs"
    with open(rs_src, "w", encoding="utf-8") as fh:
        fh.write(
            """
use std::{env, fs, thread, time::Duration};
extern "C" { fn signal(sig: i32, handler: usize) -> usize; }
fn main() {
    if env::args().skip(1).any(|a| a == "-help" || a == "--help") {
        println!("-resizeable");
        return;
    }
    if env::var_os("MOCK_XEPHYR_IGNORE_TERM").is_some_and(|v| v == "1") {
        unsafe { signal(15, 1); }
    }
    if let Some(disp) = env::args().nth(1).and_then(|s| s.strip_prefix(':').map(str::to_string)) {
        let _ = fs::write(format!("/tmp/.X{disp}-lock"), format!("{}\\n", std::process::id()));
        let _ = fs::create_dir_all("/tmp/.X11-unix");
        let _ = fs::write(format!("/tmp/.X11-unix/X{disp}"), b"");
    }
    if env::var_os("MOCK_XEPHYR_CRASH").is_some_and(|v| v == "1") {
        eprintln!("mock Xephyr mid-session crash");
        thread::sleep(Duration::from_millis(400));
        std::process::exit(23);
    }
    loop { thread::sleep(Duration::from_millis(100)); }
}
"""
        )
    subprocess.run([rustc, rs_src, "-o", dest_path], check=True)
    os.unlink(rs_src)


def write_executable(path, content):
    os.makedirs(os.path.dirname(path), exist_ok=True)
    with open(path, "w", encoding="utf-8") as fh:
        fh.write(content)
    os.chmod(path, 0o755)


def setup_mock_systemd_wrappers(mock_bin, xlsclients_script="#!/usr/bin/env bash\nexit 0\n"):
    write_executable(os.path.join(mock_bin, "xlsclients"), xlsclients_script)
    write_executable(os.path.join(mock_bin, "systemctl"), "#!/usr/bin/env bash\nexit 0\n")
    write_executable(
        os.path.join(mock_bin, "systemd-run"),
        "#!/usr/bin/env bash\n"
        "while [ \"$#\" -gt 0 ] && [ \"$1\" != \"--exec-bwrap\" ] && [[ \"$1\" != *\"safebox-core\" ]]; do\n"
        "  if [ \"$1\" = \"-p\" ]; then\n"
        "    shift\n"
        "    case \"${1:-}\" in [A-Za-z0-9]*=*) ;; *) echo \"systemd-run: invalid property: ${1:-}\" >&2; exit 1 ;; esac\n"
        "  fi\n"
        "  shift\n"
        "done\n"
        "exec \"$@\"\n",
    )


def copy_elf_with_ldd(rootfs, host_bin, guest_rel):
    dest = os.path.join(rootfs, guest_rel.lstrip("/"))
    os.makedirs(os.path.dirname(dest), exist_ok=True)
    shutil.copy2(host_bin, dest)
    os.chmod(dest, 0o755)
    ldd_out = subprocess.check_output(["ldd", host_bin], text=True)
    for token in ldd_out.split():
        if token.startswith("/") and os.path.exists(token):
            lib_dst = os.path.join(rootfs, token.lstrip("/"))
            if not os.path.exists(lib_dst):
                os.makedirs(os.path.dirname(lib_dst), exist_ok=True)
                shutil.copy2(token, lib_dst)
                os.chmod(lib_dst, 0o755)


def build_minimal_dbus_rootfs(rootfs):
    for rel in (
        "bin",
        "usr/bin",
        "usr/share/dbus-1/session.d",
        "usr/share/dbus-1/services",
        "etc/dbus-1/session.d",
        "tmp",
        "var",
        "run",
        "proc",
        "sys",
        "dev",
        "home",
    ):
        os.makedirs(os.path.join(rootfs, rel), exist_ok=True)
    open(os.path.join(rootfs, ".safebox-rootfs-complete"), "wb").close()
    for stub in (
        "etc/passwd",
        "etc/group",
        "etc/shadow",
        "etc/nsswitch.conf",
        "etc/hostname",
        "etc/hosts",
        "etc/machine-id",
        "etc/os-release",
    ):
        open(os.path.join(rootfs, stub), "wb").close()
    with open(os.path.join(rootfs, "etc/resolv.conf"), "w", encoding="utf-8") as fh:
        fh.write("nameserver 9.9.9.9\n")
    session_conf = "/usr/share/dbus-1/session.conf"
    if os.path.isfile(session_conf):
        shutil.copy2(session_conf, os.path.join(rootfs, "usr/share/dbus-1/session.conf"))
    write_executable(os.path.join(rootfs, "usr/bin/xfce4-session"), "#!/bin/sh\nexit 0\n")

    bash = shutil.which("bash")
    copy_elf_with_ldd(rootfs, bash, "/bin/bash")
    sh_link = os.path.join(rootfs, "bin/sh")
    if os.path.lexists(sh_link):
        os.unlink(sh_link)
    os.symlink("/bin/bash", sh_link)

    for tool in (
        "env",
        "mkdir",
        "cp",
        "chmod",
        "cat",
        "sed",
        "head",
        "sleep",
        "mktemp",
        "ln",
        "rm",
        "grep",
        "dbus-daemon",
        "dbus-run-session",
    ):
        src = shutil.which(tool)
        if src:
            target = f"/usr/bin/{tool}" if tool in ("env", "dbus-daemon", "dbus-run-session") else f"/bin/{tool}"
            copy_elf_with_ldd(rootfs, src, target)


def run_in_bwrap_tmpfs(td, bin_dir, home, xdg, path_env, bash_script, extra_args=(), timeout=120):
    cmd = [
        "bwrap",
        "--die-with-parent",
        "--unshare-user",
        "--unshare-pid",
        "--ro-bind",
        "/",
        "/",
        "--dev",
        "/dev",
        "--proc",
        "/proc",
        "--tmpfs",
        "/tmp",
        "--dir",
        "/tmp/.X11-unix",
        "--bind",
        td,
        td,
        "--bind",
        bin_dir,
        bin_dir,
        "--setenv",
        "HOME",
        home,
        "--setenv",
        "XDG_RUNTIME_DIR",
        xdg,
        "--setenv",
        "SAFEBOX_ALLOW_PATH_OVERRIDE",
        "1",
        "--setenv",
        "PATH",
        path_env,
        *extra_args,
        "/bin/bash",
        "-ec",
        bash_script,
    ]
    return subprocess.run(cmd, capture_output=True, text=True, timeout=timeout)


class _FakeLabel:
    def __init__(self, text=""):
        self._text = text
        self.visible = True
        self.css_classes = set()

    def set_text(self, value):
        self._text = value

    def get_text(self):
        return self._text

    def set_label(self, value):
        self._text = value

    def get_label(self):
        return self._text

    def add_css_class(self, name):
        self.css_classes.add(name)

    def remove_css_class(self, name):
        self.css_classes.discard(name)

    def set_visible(self, flag):
        self.visible = bool(flag)

    def get_visible(self):
        return self.visible


class _FakeButton(_FakeLabel):
    def __init__(self, label=""):
        super().__init__(label)
        self.sensitive = True

    def set_sensitive(self, flag):
        self.sensitive = bool(flag)


class _FakeSwitch:
    def __init__(self, active=False):
        self._active = bool(active)
        self.sensitive = True
        self.subtitle = ""

    def set_active(self, flag):
        self._active = bool(flag)

    def get_active(self):
        return self._active

    def set_sensitive(self, flag):
        self.sensitive = bool(flag)

    def set_subtitle(self, text):
        self.subtitle = text


class _FakeCombo:
    def __init__(self, items, selected=0):
        self._items = list(items)
        self._selected = selected
        self.subtitle = ""

    def set_selected(self, idx):
        self._selected = idx

    def get_selected(self):
        return self._selected

    def get_model(self):
        items = self._items

        class _Model:
            @staticmethod
            def get_string(i):
                return items[i]

        return _Model()

    def set_subtitle(self, text):
        self.subtitle = text


class _FakeSpin:
    def __init__(self, value=1):
        self._value = value

    def get_value(self):
        return self._value


class TestSafeBoxSandboxIntegration(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.core = find_rust_binary("safebox-core")
        if not cls.core:
            raise AssertionError("safebox-core binary must be built before running integration tests")

    def test_real_xephyr_host_probe_or_explicit_skip(self):
        xephyr = shutil.which("Xephyr")
        if not xephyr:
            self.skipTest("Xephyr binary not installed on host")
        display = os.environ.get("DISPLAY", "")
        if not display:
            self.skipTest("DISPLAY is unset (headless test run); unmocked host Xephyr creation skipped cleanly")
        x11_dir = "/tmp/.X11-unix"
        if not os.path.isdir(x11_dir) or not os.access(x11_dir, os.W_OK):
            self.skipTest("/tmp/.X11-unix is read-only on host (WSLg); unmocked host Xephyr skipped cleanly")

        free_num = next(
            (d for d in range(85, 99) if not os.path.exists(f"/tmp/.X11-unix/X{d}") and not os.path.exists(f"/tmp/.X{d}-lock")),
            None,
        )
        if free_num is None:
            self.skipTest("No free X11 display slot in :85..:98")
        proc = subprocess.Popen(
            [xephyr, f":{free_num}", "-nolisten", "tcp", "-screen", "640x480"],
            stdout=subprocess.PIPE,
            stderr=subprocess.PIPE,
            text=True,
        )
        try:
            sock = f"/tmp/.X11-unix/X{free_num}"
            ready = False
            for _ in range(30):
                if proc.poll() is not None:
                    break
                if os.path.exists(sock):
                    ready = True
                    break
                time.sleep(0.1)
            self.assertTrue(ready, f"Xephyr failed to bind {sock}: {proc.stderr.read()}")
        finally:
            proc.terminate()
            try:
                proc.wait(timeout=2)
            except subprocess.TimeoutExpired:
                proc.kill()
                proc.wait()

    def test_real_bwrap_guest_init_dbus_openbox_and_exit_propagation(self):
        require_bwrap_or_skip(self)
        if not (shutil.which("dbus-daemon") and shutil.which("dbus-run-session")):
            self.skipTest("dbus-daemon / dbus-run-session unavailable")

        with tempfile.TemporaryDirectory(prefix="safebox_py_it_desk_") as td:
            home = os.path.join(td, "home")
            xdg = os.path.join(td, "xdg")
            mock_bin = os.path.join(td, "mock_bin")
            rootfs = os.path.join(td, "rootfs")
            share_dir = os.path.join(td, "share")
            os.makedirs(home)
            os.makedirs(xdg)
            shutil.copytree(SHARE_DIR, share_dir)
            build_minimal_dbus_rootfs(rootfs)
            compile_mock_xephyr(os.path.join(mock_bin, "Xephyr"))
            setup_mock_systemd_wrappers(mock_bin)

            alternate_rc = os.path.join(rootfs, "usr/share/openbox/rc.xml")
            os.makedirs(os.path.dirname(alternate_rc), exist_ok=True)
            with open(alternate_rc, "w", encoding="utf-8") as rc_file:
                rc_file.write("<openbox_config>\n  debian-menu.xml\n</openbox_config>\n")
            for command in ("xterm", "pcmanfm"):
                write_executable(
                    os.path.join(rootfs, "usr/bin", command),
                    "#!/bin/sh\nprintf '%s:%s\\n' \"${0##*/}\" \"$*\" >> \"$HOME/.apps-menu-actions\"\n",
                )
            write_executable(
                os.path.join(rootfs, "usr/bin/tint2"),
                "#!/bin/sh\nexit 0\n",
            )
            write_executable(
                os.path.join(rootfs, "usr/bin/xsetroot"),
                "#!/bin/sh\nexit 0\n",
            )
            write_executable(
                os.path.join(rootfs, "usr/bin/xfce4-session"),
                "#!/bin/sh\nprintf 'PY_XFCE_SESSION_ARGS=%s\\n' \"$*\"\n",
            )
            write_executable(
                os.path.join(rootfs, "usr/bin/xmessage"),
                "#!/bin/sh\nprintf '%s\\n' \"$SAFEBOX_TEST_CHOICE\"\n"
                "exit \"$SAFEBOX_TEST_EXIT\"\n",
            )

            ob_stub = os.path.join(rootfs, "usr/bin/openbox-session")
            write_executable(
                ob_stub,
                "#!/bin/sh\n"
                "[ -n \"$DBUS_SESSION_BUS_ADDRESS\" ] || exit 11\n"
                "[ \"$XDG_CURRENT_DESKTOP\" = \"Openbox\" ] || exit 12\n"
                "[ -f \"$HOME/.config/openbox/menu.xml\" ] || exit 13\n"
                "[ -f \"$HOME/.config/openbox/rc.xml\" ] || exit 15\n"
                "! grep -q debian-menu.xml \"$HOME/.config/openbox/rc.xml\" || exit 16\n"
                "[ -f \"$HOME/.config/libfm/libfm.conf\" ] || exit 17\n"
                "[ -f \"$HOME/.config/tint2/tint2rc\" ] || exit 18\n"
                "[ -x \"$HOME/.local/bin/safebox-apps-menu\" ] || exit 23\n"
                "grep -q '^panel_items = PPPTSC$' \"$HOME/.config/tint2/tint2rc\" || exit 24\n"
                "grep -q '^panel_position = top center horizontal$' \"$HOME/.config/tint2/tint2rc\" || exit 25\n"
                "grep -q '^time1_format = %H:%M$' \"$HOME/.config/tint2/tint2rc\" || exit 26\n"
                "grep -q '^button_text = Apps$' \"$HOME/.config/tint2/tint2rc\" || exit 27\n"
                "grep -q 'safebox-apps-menu' \"$HOME/.config/tint2/tint2rc\" || exit 28\n"
                "[ -x \"$HOME/.local/bin/safebox-terminal\" ] || exit 19\n"
                "grep -q '/usr/bin/xterm' \"$HOME/.local/bin/safebox-terminal\" || exit 19\n"
                "grep -q 'button_lclick_command = .*\\/safebox-terminal' \"$HOME/.config/tint2/tint2rc\" || exit 19\n"
                "grep -q 'button_lclick_command = .*\\/pcmanfm' \"$HOME/.config/tint2/tint2rc\" || exit 20\n"
                "grep -q '^panel_size = 100% 36$' \"$HOME/.config/tint2/tint2rc\" || exit 21\n"
                "grep -q '^task_maximum_size = 160 28$' \"$HOME/.config/tint2/tint2rc\" || exit 22\n"
                "grep -q 'safebox-wallpaper.xbm' /tmp/.guest-openbox-startup.sh || exit 29\n"
                "grep -q 'xsetroot -solid \"#1e1e2e\"' /tmp/.guest-openbox-startup.sh || exit 30\n"
                "SAFEBOX_TEST_CHOICE=Applications SAFEBOX_TEST_EXIT=1 \"$HOME/.local/bin/safebox-apps-menu\" || exit 31\n"
                "SAFEBOX_TEST_CHOICE=Terminal SAFEBOX_TEST_EXIT=2 \"$HOME/.local/bin/safebox-apps-menu\" || exit 32\n"
                "SAFEBOX_TEST_CHOICE=Files SAFEBOX_TEST_EXIT=3 \"$HOME/.local/bin/safebox-apps-menu\" || exit 33\n"
                "SAFEBOX_TEST_CHOICE=Close SAFEBOX_TEST_EXIT=0 \"$HOME/.local/bin/safebox-apps-menu\" || exit 34\n"
                "grep -qx 'pcmanfm:/usr/share/applications' \"$HOME/.apps-menu-actions\" || exit 35\n"
                "grep -q '^xterm:.*SafeBox Terminal$' \"$HOME/.apps-menu-actions\" || exit 36\n"
                "grep -qx 'pcmanfm:' \"$HOME/.apps-menu-actions\" || exit 37\n"
                "[ ! -e \"$HOME/Desktop/share.desktop\" ] || exit 14\n"
                "echo \"PY_GUEST_OPENBOX_OK\"\n"
                "exit 0\n",
            )
            cmd = (
                f"\"{self.core}\" --mode rootfs --desktop openbox "
                f"--rootfs \"{rootfs}\" --share-dir \"{share_dir}\" 2 1 1280x720 0 0 0 1"
            )
            res = run_in_bwrap_tmpfs(
                td, os.path.dirname(self.core), home, xdg, f"{mock_bin}:/usr/bin:/bin", cmd
            )
            with open(os.path.join(home, ".local/share/safebox/safebox-engine.log"), encoding="utf-8") as lf:
                log_text = lf.read()
            self.assertEqual(res.returncode, 0, f"stderr={res.stderr}\nlog={log_text}")
            self.assertIn("PY_GUEST_OPENBOX_OK", log_text)

            auto_cmd = (
                f"\"{self.core}\" --mode rootfs --desktop auto "
                f"--rootfs \"{rootfs}\" --share-dir \"{share_dir}\" 2 1 1280x720 0 0 0 1"
            )
            auto_res = run_in_bwrap_tmpfs(
                td, os.path.dirname(self.core), home, xdg, f"{mock_bin}:/usr/bin:/bin", auto_cmd
            )
            self.assertEqual(
                auto_res.returncode,
                0,
                f"RootFS auto desktop should prefer XFCE: stderr={auto_res.stderr}",
            )
            with open(os.path.join(home, ".local/share/safebox/safebox-engine.log"), encoding="utf-8") as lf:
                auto_log = lf.read()
            self.assertIn("PY_XFCE_SESSION_ARGS=", auto_log)

            write_executable(ob_stub, "#!/bin/sh\necho FORCED_FAIL\nexit 37\n")
            res_fail = run_in_bwrap_tmpfs(
                td, os.path.dirname(self.core), home, xdg, f"{mock_bin}:/usr/bin:/bin", cmd
            )
            self.assertEqual(res_fail.returncode, 107)
            with open(os.path.join(home, ".local/share/safebox/safebox-engine.log"), encoding="utf-8") as lf:
                fail_log = lf.read()
            self.assertTrue("exit code 37" in fail_log or "Hata Kodu: 37" in fail_log, fail_log)

            write_executable(
                os.path.join(rootfs, "usr/bin/openbox"),
                "#!/bin/sh\n"
                "if [ \"$1\" = \"--exit\" ]; then\n"
                "  kill -TERM \"$(cat /tmp/.guest-openbox-pid)\" 2>/dev/null || true\n"
                "  exit 0\n"
                "fi\n"
                "printf '%s\\n' \"$$\" > /tmp/.guest-openbox-pid\n"
                "\"$3\"\n"
                "exec sleep 5\n",
            )
            write_executable(
                os.path.join(rootfs, "usr/bin/tint2"), "#!/bin/sh\nexit 0\n"
            )
            panel_fail = run_in_bwrap_tmpfs(
                td, os.path.dirname(self.core), home, xdg, f"{mock_bin}:/usr/bin:/bin", cmd
            )
            self.assertEqual(panel_fail.returncode, 107, panel_fail.stderr)
            panel_log = os.path.join(home, ".local/share/safebox/safebox-engine.log")
            with open(panel_log, encoding="utf-8") as engine_log:
                self.assertIn("Panel", engine_log.read())

    def test_real_bwrap_seccomp_isolation_import_and_xephyr_crash(self):
        require_bwrap_or_skip(self)

        with tempfile.TemporaryDirectory(prefix="safebox_py_it_iso_") as td:
            home = os.path.join(td, "home")
            xdg = os.path.join(td, "xdg")
            mock_bin = os.path.join(td, "mock_bin")
            share_dir = os.path.join(td, "share")
            os.makedirs(os.path.join(home, "SafeBox-Paylasim"))
            os.makedirs(xdg)
            with open(os.path.join(home, "secret_home.txt"), "w", encoding="utf-8") as fh:
                fh.write("PRIVATE_HOME")
            with open(os.path.join(home, "SafeBox-Paylasim", "secret.txt"), "w", encoding="utf-8") as fh:
                fh.write("HIDDEN_IN_HOST_RO")

            import_src = os.path.join(td, "evidence 'sample'.txt")
            with open(import_src, "wb") as fh:
                fh.write(b"READONLY_EVIDENCE")

            shutil.copytree(SHARE_DIR, share_dir)
            compile_mock_xephyr(os.path.join(mock_bin, "Xephyr"))
            setup_mock_systemd_wrappers(mock_bin)

            write_executable(
                os.path.join(share_dir, "guest-init"),
                f"""#!/usr/bin/env python3
import ctypes, errno, os, platform, socket, subprocess

assert os.listdir("/home") == ["safebox"], os.listdir("/home")
assert not os.path.exists("/root") or os.listdir("/root") == []
assert not os.path.exists("/tmp/.X11-unix/X0")
assert not os.path.exists("/dev/dri")
assert not any(n.startswith("nvidia") for n in os.listdir("/dev"))
assert os.environ.get("SAFEBOX_SHARE") == "0"
assert not os.path.exists("/home/safebox/Paylasim/secret.txt")
assert not os.path.exists("/etc/resolv.conf")

try:
    open("/usr/bin/safebox-py-ro-check", "w").write("bad")
    raise AssertionError("/usr must be read-only")
except OSError as exc:
    assert exc.errno == errno.EROFS, exc

imp = "/home/safebox/Imported/evidence 'sample'.txt"
assert open(imp, "rb").read() == b"READONLY_EVIDENCE"
try:
    open(imp, "ab").write(b"x")
    raise AssertionError("imported file must be read-only")
except OSError as exc:
    assert exc.errno in (errno.EROFS, errno.EACCES, errno.EPERM), exc

with open("/proc/net/dev", encoding="utf-8") as nf:
    ifaces = [l.split(":", 1)[0].strip() for l in nf.read().splitlines()[2:] if ":" in l]
assert ifaces == ["lo"], ifaces
s = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
try:
    s.connect(("198.51.100.1", 53))
    raise AssertionError("NET=0 should block outbound connect")
except OSError as exc:
    assert exc.errno in (errno.ENETUNREACH, errno.EACCES, errno.EPERM), exc
finally:
    s.close()

st = dict(line.split(":", 1) for line in open("/proc/self/status", encoding="utf-8") if ":" in line)
assert st["NoNewPrivs"].strip() == "1"
assert st["Seccomp"].strip() == "2"

arch = platform.machine().lower()
libc = ctypes.CDLL(None, use_errno=True)
clone3_nr = 435
unshare_nr = {{"x86_64": 272, "aarch64": 97}}[arch]
clone_nr = {{"x86_64": 56, "aarch64": 220}}[arch]
mount_nr = {{"x86_64": 165, "aarch64": 40}}[arch]
bpf_nr = {{"x86_64": 321, "aarch64": 280}}[arch]
ptrace_nr = {{"x86_64": 101, "aarch64": 117}}[arch]

ctypes.set_errno(0)
assert libc.syscall(clone3_nr, 0, 0) == -1 and ctypes.get_errno() == errno.ENOSYS
for nr in (unshare_nr, mount_nr, bpf_nr, ptrace_nr):
    ctypes.set_errno(0)
    assert libc.syscall(nr, 0, 0, 0, 0, 0, 0) == -1 and ctypes.get_errno() == errno.EPERM
ctypes.set_errno(0)
assert libc.syscall(clone_nr, 0x10000000, 0, 0, 0, 0) == -1 and ctypes.get_errno() == errno.EPERM
subprocess.run(["/bin/true"], check=True)
print("PY_ISOLATION_SECCOMP_OK", flush=True)
""",
            )

            cmd = (
                f"\"{self.core}\" --mode host --share-dir \"{share_dir}\" "
                f"--import-file \"{import_src}\" 2 1 1280x720 1 0 0 1"
            )
            res = run_in_bwrap_tmpfs(
                td, os.path.dirname(self.core), home, xdg, f"{mock_bin}:/usr/bin:/bin", cmd
            )
            with open(os.path.join(home, ".local/share/safebox/safebox-engine.log"), encoding="utf-8") as lf:
                log_text = lf.read()
            self.assertEqual(res.returncode, 0, f"stderr={res.stderr}\nlog={log_text}")
            self.assertIn("PY_ISOLATION_SECCOMP_OK", log_text)
            self.assertFalse(os.path.exists(os.path.join(xdg, "safebox/safebox-imported-file")))

            # Unexpected mid-session Xephyr crash -> exit 102 and clean cleanup
            write_executable(
                os.path.join(share_dir, "guest-init"),
                "#!/bin/sh\nwhile true; do sleep 0.1; done\n",
            )
            crash_res = run_in_bwrap_tmpfs(
                td,
                os.path.dirname(self.core),
                home,
                xdg,
                f"{mock_bin}:/usr/bin:/bin",
                f"\"{self.core}\" --mode host --share-dir \"{share_dir}\" 2 1 1280x720 0 0 0 1",
                extra_args=("--setenv", "MOCK_XEPHYR_CRASH", "1"),
            )
            self.assertEqual(crash_res.returncode, 102, crash_res.stderr)
            self.assertFalse(os.path.exists(os.path.join(xdg, "safebox/safebox-state.json")))
            self.assertFalse(os.path.exists(os.path.join(xdg, "safebox/safebox-core.pid")))

    def test_gui_profile_switching_host_ro_forcing_and_non_persistence(self):
        with tempfile.TemporaryDirectory(prefix="safebox_py_it_prof_") as config_home:
            with mock.patch.dict(os.environ, {"XDG_CONFIG_HOME": config_home}):
                gui = safebox_gui.SafeBoxGUI.__new__(safebox_gui.SafeBoxGUI)
                gui.language = "en"
                gui._appearance_index = 0
                gui._updating_settings = False
                gui.selected_profile = "balanced"
                gui.watchdog_enabled = True
                gui.user_settings = safebox_gui_state.default_user_settings()
                gui.console_view = object()
                gui.append_log = mock.Mock()
                gui.refresh_status = mock.Mock()
                gui.cpu_combo = _FakeSpin(1)
                gui.ram_stepper = _FakeSpin(2048)
                gui.res_combo = _FakeCombo(["1280x720", "1366x768"], 0)
                gui.sandbox_mode_combo = _FakeCombo(["Instant Host", "Isolated RootFS"], 1)
                gui.desktop_environment_combo = _FakeCombo(["Auto"], 0)
                gui.profile_combo = _FakeCombo(["—", "Strict", "Balanced", "Dev"], 2)
                gui.chk_seccomp = _FakeSwitch(True)
                gui.chk_net = _FakeSwitch(True)
                gui.chk_audio = _FakeSwitch(True)
                gui.chk_share = _FakeSwitch(False)
                gui.chk_experimental_writable = _FakeSwitch(False)
                gui.chk_experimental_sudo = _FakeSwitch(False)
                gui.profile_badge = _FakeLabel()
                gui.seccomp_warning_badge = _FakeLabel()

                gui._update_permission_availability()
                self.assertEqual(gui.active_profile_name, "balanced")
                self.assertEqual(gui.profile_combo.get_selected(), 2)
                self.assertTrue(gui.chk_share.sensitive)

                # Switch to Dev (rootfs, net=True, audio=True, overlay=True)
                gui.profile_combo.set_selected(3)
                gui._on_profile_selected(gui.profile_combo, None)
                self.assertEqual(gui.active_profile_name, "dev")
                self.assertEqual(gui.profile_combo.get_selected(), 3)
                self.assertTrue(gui.chk_net.get_active())
                self.assertFalse(gui.chk_share.get_active())
                self.assertTrue(gui.chk_share.sensitive)
                self.assertTrue(gui.chk_experimental_writable.get_active())

                # Switch to Strict (rootfs, net=False, share=False)
                gui.profile_combo.set_selected(1)
                gui._on_profile_selected(gui.profile_combo, None)
                self.assertEqual(gui.active_profile_name, "strict")
                self.assertEqual(gui.profile_combo.get_selected(), 1)
                self.assertFalse(gui.chk_net.get_active())
                self.assertFalse(gui.chk_share.get_active())

                # Toggle share ON in RootFS, then switch mode to Host RO -> forces SHARE=0
                gui.chk_share.set_active(True)
                gui._on_permission_toggled()
                self.assertEqual(gui.active_profile_name, "custom")
                gui.sandbox_mode_combo.set_selected(0)
                gui._on_launcher_mode_changed()
                self.assertFalse(gui.chk_share.get_active())
                self.assertFalse(gui.chk_share.sensitive)
                self.assertEqual(gui.active_profile_name, "custom")

                # Verify settings.json persisted only safe launcher fields, never permissions
                settings_path = os.path.join(config_home, "safebox", "settings.json")
                with open(settings_path, encoding="utf-8") as fh:
                    persisted = json.load(fh)
                self.assertEqual(
                    set(persisted.keys()),
                    {
                        "language",
                        "theme",
                        "cpu_limit",
                        "ram_limit",
                        "ram_limit_mb",
                        "resolution",
                        "start_fullscreen",
                        "sandbox_mode",
                        "desktop_environment",
                        "watchdog_enabled",
                        "session_report_enabled",
                    },
                )

    def test_gui_watchdog_two_strike_and_stop_recovery_with_real_core(self):
        require_bwrap_or_skip(self)

        with tempfile.TemporaryDirectory(prefix="safebox_py_it_wd_") as td:
            home = os.path.join(td, "home")
            xdg = os.path.join(td, "xdg")
            mock_bin = os.path.join(td, "mock_bin")
            share_dir = os.path.join(td, "share")
            rt = os.path.join(xdg, "safebox")
            freeze_flag = os.path.join(td, "freeze")
            ready_flag = os.path.join(td, "ready")
            os.makedirs(home)
            os.makedirs(xdg)
            shutil.copytree(SHARE_DIR, share_dir)
            compile_mock_xephyr(os.path.join(mock_bin, "Xephyr"))
            setup_mock_systemd_wrappers(
                mock_bin,
                xlsclients_script=f"#!/usr/bin/env bash\nif [ -f \"{freeze_flag}\" ]; then exit 1; fi\nexit 0\n",
            )
            write_executable(
                os.path.join(share_dir, "guest-init"),
                "#!/bin/sh\nwhile true; do sleep 0.1; done\n",
            )

            # Launch real safebox-core inside bwrap tmpfs, drive SafeBoxGUI watchdog & stop recovery
            # Note: since SafeBoxGUI runs on host, run a host-side mock Xephyr? No — run the GUI probe
            # inside the SAME bwrap namespace using python3 so GUI calls real safebox-core status/stop!
            gui_probe = f"""
import json, os, sys, time
sys.path.insert(0, {SHARE_DIR!r})
import safebox_gui, safebox_gui_state
from unittest import mock

logs = []
gui = safebox_gui.SafeBoxGUI.__new__(safebox_gui.SafeBoxGUI)
gui.language = "en"
gui.watchdog_enabled = True
gui._watchdog_strikes = 0
gui._watchdog_state = "idle"
gui._watchdog_unresponsive = False
gui._watchdog_reason_key = None
gui._status_data = {{}}
gui._status_diagnostic = None
gui._last_status_diagnostic = None
gui._last_status_diagnostic_language = None
gui._status_refresh_pending = False
gui._busy_starting = False
gui._busy_importing = False
gui._busy_installing = False
gui._busy_stopping = False
gui._last_cpu_sample = None
gui._last_cpu_display = None
gui._last_cgroup_error = None
gui._last_cgroup_error_language = None
gui.console_view = object()
gui.status_badge = type("L", (), {{"set_text": lambda self, t: setattr(self, "t", t), "add_css_class": lambda *a: None, "remove_css_class": lambda *a: None}})()
gui.rootfs_badge = type("L", (), {{"set_text": lambda self, t: setattr(self, "t", t), "add_css_class": lambda *a: None, "remove_css_class": lambda *a: None}})()
gui.btn_stop = type("B", (), {{"set_visible": lambda self, v: setattr(self, "vis", v), "set_sensitive": lambda *a: None, "set_label": lambda self, t: setattr(self, "lbl", t), "add_css_class": lambda *a: None, "remove_css_class": lambda *a: None}})()
gui.btn_install_rootfs = type("B", (), {{"set_visible": lambda *a: None, "set_sensitive": lambda *a: None, "set_label": lambda *a: None, "add_css_class": lambda *a: None, "remove_css_class": lambda *a: None}})()
gui.btn_start = type("B", (), {{"set_sensitive": lambda *a: None, "set_label": lambda self, t: setattr(self, "lbl", t), "add_css_class": lambda *a: None, "remove_css_class": lambda *a: None}})()
gui.btn_import_file = type("B", (), {{"set_sensitive": lambda *a: None, "set_label": lambda *a: None, "add_css_class": lambda *a: None, "remove_css_class": lambda *a: None}})()
gui.cpu_usage_value = type("L", (), {{"set_text": lambda self, t: setattr(self, "t", t)}})()
gui.memory_usage_value = type("L", (), {{"set_text": lambda self, t: setattr(self, "t", t)}})()
gui.sandbox_mode_combo = type("C", (), {{"get_selected": lambda self: 0}})()
gui.append_log = lambda text, is_error=False: logs.append((text, is_error))
done_stop = []
def fake_idle_add(fn, *args):
    res = fn(*args)
    if fn.__name__ == "_finish_stop_sandbox":
        done_stop.append(args[0])
    return res
gui.GLib = type("G", (), {{"idle_add": staticmethod(fake_idle_add)}})

with mock.patch.object(safebox_gui_state, "resolve_bin", return_value={self.core!r}), \
     mock.patch.object(safebox_gui, "resolve_bin", return_value={self.core!r}):
    st, diag = gui._query_core_status_with_diagnostic()
    assert st["running"] is True and st["health_state"] == "healthy", st
    gui._finish_status_refresh(st, diag)
    assert gui._watchdog_state == "healthy"
    assert gui.btn_start.lbl == safebox_gui_state.translate("en", "stop"), gui.btn_start.lbl

    # Freeze desktop heartbeat -> strike 1 enters checking (no alert), strike 2 alerts & updates status badge
    open({freeze_flag!r}, "w").close()
    old = time.time() - 25
    os.utime({os.path.join(rt, "safebox-desktop-heartbeat")!r}, (old, old))
    time.sleep(2.2)
    st_bad, diag_bad = gui._query_core_status_with_diagnostic()
    assert st_bad["running"] is True and st_bad["health_state"] == "desktop_unresponsive", st_bad
    gui._finish_status_refresh(st_bad, diag_bad)
    assert gui._watchdog_state == "checking" and gui._watchdog_strikes == 1
    assert not gui._watchdog_unresponsive
    gui._finish_status_refresh(st_bad, diag_bad)
    assert gui._watchdog_state == "desktop_unresponsive" and gui._watchdog_strikes == 2
    assert gui._watchdog_unresponsive is True
    assert gui.btn_start.lbl == safebox_gui_state.translate("en", "stop"), gui.btn_start.lbl
    assert gui.status_badge.t == safebox_gui_state.translate("en", "status_desktop_unresponsive"), gui.status_badge.t
    assert any("Desktop session unresponsive" in msg for msg, err in logs if err)

    # Trigger GUI stop recovery (real safebox-core stop)
    gui._stop_sandbox()
    for _ in range(80):
        if done_stop:
            break
        time.sleep(0.1)
    assert done_stop == [0], done_stop
    st_after, _ = gui._query_core_status_with_diagnostic()
    assert st_after["running"] is False
print("GUI_WATCHDOG_RECOVERY_OK")
"""
            gui_probe_path = os.path.join(td, "gui_probe.py")
            with open(gui_probe_path, "w", encoding="utf-8") as fh:
                fh.write(gui_probe)

            script = f"""
EPID=""
cleanup_bg() {{
  if [ -n "$EPID" ] && kill -0 "$EPID" 2>/dev/null; then
    "{self.core}" stop >/dev/null 2>&1 || true
    kill -TERM "$EPID" 2>/dev/null || true
    sleep 0.2
    kill -KILL "$EPID" 2>/dev/null || true
    wait "$EPID" 2>/dev/null || true
  fi
}}
trap cleanup_bg EXIT INT TERM
"{self.core}" --mode host --share-dir "{share_dir}" 2 1 1280x720 0 0 0 1 >/tmp/core.out 2>/tmp/core.err &
EPID=$!
for _ in $(seq 1 60); do
  if [ -f "{rt}/safebox-state.json" ] && [ -f "{rt}/safebox-bwrap.json" ] && [ -f "{rt}/safebox-desktop-heartbeat" ]; then
    break
  fi
  sleep 0.1
done
"{sys.executable}" "{gui_probe_path}"
wait "$EPID" || true
EPID=""
test ! -f "{rt}/safebox-state.json"
echo "PY_GUI_WATCHDOG_STOP_OK"
"""
            res = run_in_bwrap_tmpfs(
                td, os.path.dirname(self.core), home, xdg, f"{mock_bin}:/usr/bin:/bin", script
            )
            self.assertEqual(res.returncode, 0, f"stdout={res.stdout}\nstderr={res.stderr}")
            self.assertIn("GUI_WATCHDOG_RECOVERY_OK", res.stdout)
            self.assertIn("PY_GUI_WATCHDOG_STOP_OK", res.stdout)

    def test_real_systemd_run_cgroup_limits_and_fallback(self):
        require_bwrap_or_skip(self)

        with tempfile.TemporaryDirectory(prefix="safebox_py_it_cg_") as td:
            home = os.path.join(td, "home")
            xdg = os.path.join(td, "xdg")
            rt = os.path.join(xdg, "safebox")
            os.makedirs(home)
            os.makedirs(rt, mode=0o700)
            os.chmod(rt, 0o700)

            env = os.environ.copy()
            env["HOME"] = home
            env["XDG_RUNTIME_DIR"] = xdg

            # Cgroup fallback check when bwrap is outside safebox-app.scope
            child = subprocess.Popen(
                [
                    "bwrap",
                    "--unshare-user",
                    "--unshare-pid",
                    "--unshare-uts",
                    "--hostname",
                    "safebox-sandbox",
                    "--ro-bind",
                    "/",
                    "/",
                    "--dev",
                    "/dev",
                    "--proc",
                    "/proc",
                    "/bin/sleep",
                    "4",
                ]
            )
            try:
                bwrap_json = os.path.join(rt, "safebox-bwrap.json")
                state_json = os.path.join(rt, "safebox-state.json")
                with open(bwrap_json, "w", encoding="utf-8") as fh:
                    json.dump({"child-pid": child.pid}, fh)
                os.chmod(bwrap_json, 0o600)
                with open(state_json, "w", encoding="utf-8") as fh:
                    json.dump({"mode": "host", "desktop": "Openbox"}, fh)
                os.chmod(state_json, 0o600)

                st = subprocess.run([self.core, "status", "--json"], env=env, capture_output=True, text=True)
                self.assertEqual(st.returncode, 0)
                payload = json.loads(st.stdout)
                self.assertTrue(payload["running"])
                self.assertFalse(payload["cgroup_ok"])
            finally:
                child.kill()
                child.wait()
                for name in ("safebox-bwrap.json", "safebox-state.json"):
                    p = os.path.join(rt, name)
                    if os.path.exists(p):
                        os.unlink(p)

            # Live systemd-run --user --scope check
            unit = f"safebox-py-probe-{os.getpid()}.scope"
            probe = subprocess.run(
                ["systemd-run", "--user", "--scope", f"--unit={unit}", "/bin/true"],
                capture_output=True,
                text=True,
            )
            subprocess.run(["systemctl", "--user", "stop", unit], capture_output=True)
            subprocess.run(["systemctl", "--user", "reset-failed", unit], capture_output=True)
            if probe.returncode != 0:
                self.skipTest(f"systemd-run --user --scope unavailable: {probe.stderr.strip()}")

            meminfo = os.path.join(td, "meminfo")
            cpu_online = os.path.join(td, "online")
            with open(meminfo, "w", encoding="utf-8") as fh:
                fh.write("MemTotal:       1048576 kB\nMemFree:        800000 kB\n")
            with open(cpu_online, "w", encoding="utf-8") as fh:
                fh.write("0-0\n")

            bwrap_json = os.path.join(rt, "safebox-bwrap.json")
            state_json = os.path.join(rt, "safebox-state.json")
            hb = os.path.join(rt, "safebox-heartbeat")
            with open(state_json, "w", encoding="utf-8") as fh:
                json.dump({"mode": "host", "desktop": "Openbox", "ram_gb": 1, "cpu_cores": 1}, fh)
            os.chmod(state_json, 0o600)
            with open(hb, "wb") as fh:
                fh.write(b"alive\n")
            os.chmod(hb, 0o600)

            scoped = subprocess.Popen(
                [
                    "taskset",
                    "-c",
                    "0",
                    "systemd-run",
                    "--user",
                    "--scope",
                    "--unit=safebox-app.scope",
                    "-p",
                    "MemoryMax=1G",
                    "-p",
                    "CPUQuota=100%",
                    self.core,
                    "--exec-bwrap",
                    bwrap_json,
                    "--",
                    "bwrap",
                    "--unshare-user",
                    "--unshare-pid",
                    "--unshare-uts",
                    "--unshare-net",
                    "--unshare-cgroup-try",
                    "--hostname",
                    "safebox-sandbox",
                    "--ro-bind",
                    "/",
                    "/",
                    "--dev",
                    "/dev",
                    "--proc",
                    "/proc",
                    "--ro-bind",
                    meminfo,
                    "/proc/meminfo",
                    "--tmpfs",
                    "/sys",
                    "--ro-bind",
                    cpu_online,
                    "/sys/devices/system/cpu/online",
                    "--info-fd",
                    "8",
                    "/bin/sh",
                    "-c",
                    "grep -q 'MemTotal:       1048576 kB' /proc/meminfo && grep -q '^0-0$' /sys/devices/system/cpu/online && sleep 2.2",
                ]
            )
            try:
                live_ok = False
                for _ in range(40):
                    bwrap_ready = False
                    if os.path.isfile(bwrap_json):
                        with open(bwrap_json, encoding="utf-8") as bf:
                            bwrap_ready = "child-pid" in bf.read()
                    if bwrap_ready:
                        res = subprocess.run([self.core, "status", "--json"], env=env, capture_output=True, text=True)
                        self.assertEqual(res.returncode, 0)
                        data = json.loads(res.stdout)
                        if data.get("cgroup_ok") is True and data.get("cgroup_error") is None:
                            self.assertEqual(data["cpus_allowed"], "0")
                            self.assertEqual(data["no_new_privs"], "1")
                            self.assertIsInstance(data["memory_usage_bytes"], int)
                            self.assertGreater(data["memory_usage_bytes"], 0)
                            self.assertIsInstance(data["cpu_usage_usec"], int)
                            self.assertGreaterEqual(data["cpu_usage_usec"], 0)
                            live_ok = True
                            break
                    time.sleep(0.05)
                self.assertTrue(live_ok, "Live cgroup_ok=true status telemetry was not observed")
                self.assertEqual(scoped.wait(), 0)
            finally:
                if scoped.poll() is None:
                    scoped.kill()
                    scoped.wait()
                subprocess.run(["systemctl", "--user", "stop", "safebox-app.scope"], capture_output=True)
                subprocess.run(["systemctl", "--user", "reset-failed", "safebox-app.scope"], capture_output=True)

    def test_security_hardening_artifacts_and_bystander_stop_cli(self):
        with tempfile.TemporaryDirectory(prefix="safebox_py_it_sec_") as td:
            home = os.path.join(td, "home")
            xdg = os.path.join(td, "xdg")
            os.makedirs(home)
            os.makedirs(xdg, mode=0o755)
            os.chmod(xdg, 0o755)

            env = os.environ.copy()
            env["HOME"] = home
            env["XDG_RUNTIME_DIR"] = xdg

            # Valid initialization enforces 0700 log_dir, 0600 engine.log, 0700 runtime_dir, leaves xdg 0755 untouched
            res = subprocess.run(
                [self.core, "--mode", "host", "--share-dir", os.path.join(td, "missing_share"), "2", "1", "1280x720", "0", "0", "0", "1"],
                env=env,
                capture_output=True,
                text=True,
            )
            self.assertEqual(res.returncode, 103)
            self.assertEqual(os.stat(xdg).st_mode & 0o777, 0o755)
            self.assertEqual(os.stat(os.path.join(home, ".local/share/safebox")).st_mode & 0o777, 0o700)
            self.assertEqual(os.stat(os.path.join(home, ".local/share/safebox/safebox-engine.log")).st_mode & 0o777, 0o600)
            rt = os.path.join(xdg, "safebox")
            self.assertEqual(os.stat(rt).st_mode & 0o777, 0o700)

            # Symlinked state_json fails closed on status --json and stop without reading victim
            victim = os.path.join(td, "victim.txt")
            with open(victim, "w", encoding="utf-8") as fh:
                fh.write("KEEP")
            state_path = os.path.join(rt, "safebox-state.json")
            os.symlink(victim, state_path)
            self.assertEqual(subprocess.run([self.core, "status", "--json"], env=env, capture_output=True).returncode, 1)
            self.assertEqual(subprocess.run([self.core, "stop"], env=env, capture_output=True).returncode, 1)
            os.unlink(state_path)

            # Reused PID / mismatched starttime bystander protection in stop
            bystander = subprocess.Popen(["sleep", "15"])
            try:
                with open(state_path, "w", encoding="utf-8") as fh:
                    json.dump({"core_pid": bystander.pid, "core_starttime": 1}, fh)
                os.chmod(state_path, 0o600)
                stop_res = subprocess.run([self.core, "stop"], env=env, capture_output=True, text=True)
                self.assertEqual(stop_res.returncode, 0, stop_res.stderr)
                self.assertIsNone(bystander.poll(), "Bystander process with mismatched identity must not be killed")
                self.assertFalse(os.path.exists(state_path))
            finally:
                bystander.kill()
                bystander.wait()

            with mock.patch.dict(os.environ, {"HOME": home, "XDG_RUNTIME_DIR": xdg}):
                logs = []
                completed = []
                safebox_diagnostics.run_diagnostics(
                    is_ultra=False,
                    expected_ram_gb=2,
                    expected_cpu_cores=1,
                    net_shared=False,
                    seccomp_enabled=True,
                    sandbox_mode="host",
                    language="en",
                    query_status_fn=lambda: json.loads(
                        subprocess.check_output([self.core, "status", "--json"], env=env, text=True)
                    ),
                    find_pid_fn=lambda **_kw: None,
                    log_fn=logs.append,
                    on_complete_fn=lambda: completed.append(True),
                )
                self.assertEqual(completed, [True])
                self.assertTrue(any("Instant Host Mode" in line for line in logs), logs)

            # --import-file rejects symlink to regular file, FIFO, and oversized >256 MiB
            real_file = os.path.join(td, "real.txt")
            link_file = os.path.join(td, "link.txt")
            with open(real_file, "w", encoding="utf-8") as fh:
                fh.write("data")
            os.symlink(real_file, link_file)
            imp_res = subprocess.run(
                [self.core, "--mode", "host", "--import-file", link_file],
                env=env,
                capture_output=True,
                text=True,
            )
            self.assertEqual(imp_res.returncode, 1)
            self.assertFalse(os.path.exists(os.path.join(rt, "safebox-imported-file")))

            fifo_file = os.path.join(td, "import.fifo")
            os.mkfifo(fifo_file)
            fifo_res = subprocess.run(
                [self.core, "--mode", "host", "--import-file", fifo_file],
                env=env,
                capture_output=True,
                text=True,
                timeout=3,
            )
            self.assertEqual(fifo_res.returncode, 1)
            self.assertFalse(os.path.exists(os.path.join(rt, "safebox-imported-file")))

            big_file = os.path.join(td, "too_big.bin")
            with open(big_file, "wb") as fh:
                fh.truncate(256 * 1024 * 1024 + 1)
            big_res = subprocess.run(
                [self.core, "--mode", "host", "--import-file", big_file],
                env=env,
                capture_output=True,
                text=True,
            )
            self.assertEqual(big_res.returncode, 1)
            self.assertFalse(os.path.exists(os.path.join(rt, "safebox-imported-file")))

            # Symlinked lock, bwrap.json, seccomp.bpf, heartbeat, engine.log, and runtime_dir fail closed
            for artifact in ("safebox.lock", "safebox-bwrap.json", "safebox-core.pid"):
                ap = os.path.join(rt, artifact)
                if os.path.lexists(ap):
                    os.unlink(ap)
                os.symlink(victim, ap)
                if artifact == "safebox.lock":
                    self.assertEqual(
                        subprocess.run([self.core, "--mode", "host"], env=env, capture_output=True).returncode, 1
                    )
                else:
                    self.assertEqual(subprocess.run([self.core, "stop"], env=env, capture_output=True).returncode, 1)
                os.unlink(ap)

            bpf_link = os.path.join(rt, "safebox-seccomp.bpf")
            os.symlink(victim, bpf_link)
            self.assertEqual(
                subprocess.run(
                    [self.core, "--exec-bwrap", os.path.join(rt, "probe.json"), "--seccomp-bpf", bpf_link, "--", "/bin/true"],
                    env=env,
                    capture_output=True,
                ).returncode,
                1,
            )
            os.unlink(bpf_link)

            log_path = os.path.join(home, ".local/share/safebox/safebox-engine.log")
            os.unlink(log_path)
            os.symlink(victim, log_path)
            self.assertEqual(
                subprocess.run([self.core, "--mode", "host"], env=env, capture_output=True).returncode, 1
            )
            with open(victim, encoding="utf-8") as fh:
                self.assertEqual(fh.read(), "KEEP")
            os.unlink(log_path)

            shutil.rmtree(rt)
            real_rt = os.path.join(td, "real_rt")
            os.makedirs(real_rt)
            os.symlink(real_rt, rt)
            self.assertEqual(subprocess.run([self.core, "status", "--json"], env=env, capture_output=True).returncode, 1)
            self.assertEqual(subprocess.run([self.core, "stop"], env=env, capture_output=True).returncode, 1)

    def test_real_bwrap_rootfs_modes_and_emergency_stop_sigkill_escalation(self):
        require_bwrap_or_skip(self)

        with tempfile.TemporaryDirectory(prefix="safebox_py_it_rf_") as td:
            home = os.path.join(td, "home")
            xdg = os.path.join(td, "xdg")
            mock_bin = os.path.join(td, "mock_bin")
            share_dir = os.path.join(td, "share")
            rootfs = os.path.join(td, "rootfs")
            rt = os.path.join(xdg, "safebox")
            os.makedirs(os.path.join(home, "SafeBox-Paylasim"))
            os.makedirs(xdg)
            with open(os.path.join(home, "SafeBox-Paylasim/from_host.txt"), "w", encoding="utf-8") as fh:
                fh.write("SHARED_PAYLOAD")

            shutil.copytree(SHARE_DIR, share_dir)
            build_minimal_dbus_rootfs(rootfs)
            compile_mock_xephyr(os.path.join(mock_bin, "Xephyr"))
            setup_mock_systemd_wrappers(mock_bin)

            # RootFS NET=0 masks /etc/resolv.conf with /dev/null & isolates SHARE=0
            write_executable(
                os.path.join(share_dir, "guest-init"),
                "#!/bin/sh\n"
                "test ! -s /etc/resolv.conf\n"
                "test \"${SAFEBOX_SHARE}\" = \"0\"\n"
                "test ! -e /home/safebox/Paylasim/from_host.txt\n"
                "echo ROOTFS_STRICT_OK\n",
            )
            strict_res = run_in_bwrap_tmpfs(
                td,
                os.path.dirname(self.core),
                home,
                xdg,
                f"{mock_bin}:/usr/bin:/bin",
                f"\"{self.core}\" --mode rootfs --rootfs \"{rootfs}\" --share-dir \"{share_dir}\" 2 1 1280x720 0 0 0 1",
            )
            with open(os.path.join(home, ".local/share/safebox/safebox-engine.log"), encoding="utf-8") as lf:
                strict_log = lf.read()
            self.assertEqual(strict_res.returncode, 0, f"stderr={strict_res.stderr}\nlog={strict_log}")
            self.assertIn("ROOTFS_STRICT_OK", strict_log)

            # Emergency stop SIGTERM -> SIGKILL escalation when guest & Xephyr ignore SIGTERM
            write_executable(
                os.path.join(share_dir, "guest-init"),
                "#!/bin/sh\ntrap '' TERM\nwhile true; do sleep 0.1; done\n",
            )
            kill_script = f"""
EPID=""
cleanup_bg() {{
  if [ -n "$EPID" ] && kill -0 "$EPID" 2>/dev/null; then
    "{self.core}" stop >/dev/null 2>&1 || true
    kill -TERM "$EPID" 2>/dev/null || true
    sleep 0.2
    kill -KILL "$EPID" 2>/dev/null || true
    wait "$EPID" 2>/dev/null || true
  fi
}}
trap cleanup_bg EXIT INT TERM
MOCK_XEPHYR_IGNORE_TERM=1 "{self.core}" --mode host --share-dir "{share_dir}" 2 1 1280x720 0 0 0 1 >/tmp/k.out 2>/tmp/k.err &
EPID=$!
for _ in $(seq 1 60); do
  if [ -f "{rt}/safebox-state.json" ] && [ -f "{rt}/safebox-bwrap.json" ] && grep -q child-pid "{rt}/safebox-bwrap.json"; then
    break
  fi
  sleep 0.1
done
XPID=$(sed -n 's/.*"xephyr_pid": \\([0-9]*\\).*/\\1/p' "{rt}/safebox-state.json")
"{self.core}" stop
wait "$EPID" || true
EPID=""
for _ in $(seq 1 40); do
  [ ! -d "/proc/$XPID" ] && break
  sleep 0.05
done
test ! -d "/proc/$XPID" || grep -q '^State:[[:space:]]*Z' "/proc/$XPID/status" 2>/dev/null
test ! -f "{rt}/safebox-state.json"
echo "PY_ESCALATION_STOP_OK"
"""
            esc_res = run_in_bwrap_tmpfs(
                td, os.path.dirname(self.core), home, xdg, f"{mock_bin}:/usr/bin:/bin", kill_script
            )
            self.assertEqual(esc_res.returncode, 0, f"stdout={esc_res.stdout}\nstderr={esc_res.stderr}")
            self.assertIn("PY_ESCALATION_STOP_OK", esc_res.stdout)


if __name__ == "__main__":
    unittest.main()
