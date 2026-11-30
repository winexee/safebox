#!/usr/bin/env python3
# -*- coding: utf-8 -*-
"""Automated integration, packaging, and safety-invariant tests for SafeBox."""

import configparser
import glob
import json
import os
import py_compile
import re
import shutil
import subprocess
import sys
import tempfile
import unittest
import xml.etree.ElementTree as ET
from unittest import mock

REPO_ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
SHARE_DIR = os.path.join(REPO_ROOT, "usr", "share", "safebox")
if SHARE_DIR not in sys.path:
    sys.path.insert(0, SHARE_DIR)

import safebox_gui_state
import safebox_gui


class TestSafeBoxUserSettings(unittest.TestCase):
    def test_save_and_load_user_settings_from_xdg_config(self):
        with tempfile.TemporaryDirectory() as config_home:
            previous = os.environ.get("XDG_CONFIG_HOME")
            os.environ["XDG_CONFIG_HOME"] = config_home
            try:
                expected = {
                    "language": "en",
                    "theme": "dark",
                    "cpu_limit": 1,
                    "ram_limit": 6,
                    "resolution": "1920x1080",
                    "sandbox_mode": "rootfs",
                    "desktop_environment": "xfce",
                    "watchdog_enabled": True,
                }
                self.assertTrue(safebox_gui_state.save_user_settings(expected))
                self.assertEqual(safebox_gui_state.load_user_settings(), expected)
            finally:
                if previous is None:
                    os.environ.pop("XDG_CONFIG_HOME", None)
                else:
                    os.environ["XDG_CONFIG_HOME"] = previous

    def test_corrupt_or_invalid_settings_fall_back_to_defaults(self):
        with tempfile.TemporaryDirectory() as config_home:
            settings_dir = os.path.join(config_home, "safebox")
            os.makedirs(settings_dir)
            settings_path = os.path.join(settings_dir, "settings.json")
            defaults = safebox_gui_state.default_user_settings()
            with open(settings_path, "w", encoding="utf-8") as settings_file:
                settings_file.write("{invalid json")
            self.assertEqual(safebox_gui_state.load_user_settings(config_home), defaults)

            with open(settings_path, "w", encoding="utf-8") as settings_file:
                json.dump(
                    {
                        "language": "xx",
                        "theme": "neon",
                        "cpu_limit": 0,
                        "ram_limit": 99,
                        "resolution": "not-a-resolution",
                        "sandbox_mode": "unsafe",
                        "desktop_environment": "unknown",
                    },
                    settings_file,
                )
            self.assertEqual(safebox_gui_state.load_user_settings(config_home), defaults)

    def test_settings_ignore_injected_security_permissions(self):
        with tempfile.TemporaryDirectory() as config_home:
            settings_dir = os.path.join(config_home, "safebox")
            os.makedirs(settings_dir)
            settings_path = os.path.join(settings_dir, "settings.json")
            injected = {
                "language": "en",
                "theme": "light",
                "cpu_limit": 1,
                "ram_limit": 2,
                "resolution": "1024x768",
                "sandbox_mode": "host",
                "desktop_environment": "auto",
                "watchdog_enabled": True,
                "network": True,
                "audio": True,
                "shared_folder": True,
                "seccomp": False,
            }
            with open(settings_path, "w", encoding="utf-8") as settings_file:
                json.dump(injected, settings_file)
            loaded = safebox_gui_state.load_user_settings(config_home)
            self.assertEqual(
                loaded,
                {
                    "language": "en",
                    "theme": "light",
                    "cpu_limit": 1,
                    "ram_limit": 2,
                    "resolution": "1024x768",
                    "sandbox_mode": "host",
                    "desktop_environment": "auto",
                    "watchdog_enabled": True,
                },
            )
            self.assertTrue(safebox_gui_state.save_user_settings(injected, config_home))
            with open(settings_path, encoding="utf-8") as settings_file:
                self.assertEqual(set(json.load(settings_file)), set(loaded))


class TestSafeBoxStatusHelpers(unittest.TestCase):
    def test_parse_host_mode_status_uses_explicit_json_key(self):
        self.assertEqual(
            safebox_gui_state.parse_host_mode_status({"host_mode_ok": True}),
            (True, ()),
        )
        self.assertEqual(
            safebox_gui_state.parse_host_mode_status(
                {"host_mode_ok": False, "host_mode_missing": ["bwrap", "Xephyr"]}
            ),
            (False, ("bwrap", "Xephyr")),
        )
        self.assertEqual(safebox_gui_state.parse_host_mode_status({}), (None, None))
        self.assertEqual(
            safebox_gui_state.parse_host_mode_status({"host_mode_ok": False}),
            (None, None),
        )

    def test_resolve_bin_checks_source_build_and_path(self):
        with tempfile.TemporaryDirectory() as temp_dir:
            repo_root = os.path.join(temp_dir, "checkout")
            source_file = os.path.join(repo_root, "usr", "share", "safebox", "safebox_gui_state.py")
            os.makedirs(os.path.dirname(source_file))
            os.makedirs(os.path.join(repo_root, "crates", "safebox-core"))
            with open(os.path.join(repo_root, "Cargo.toml"), "w", encoding="utf-8") as manifest:
                manifest.write("[workspace]\n")

            path_dir = os.path.join(temp_dir, "path-bin")
            release_bin = os.path.join(repo_root, "target", "release", "safebox-core")
            debug_bin = os.path.join(repo_root, "target", "debug", "safebox-core")
            path_core = os.path.join(path_dir, "safebox-core")
            path_setup = os.path.join(path_dir, "safebox-setup")
            for path in (release_bin, debug_bin, path_core, path_setup):
                os.makedirs(os.path.dirname(path), exist_ok=True)
                with open(path, "w", encoding="utf-8") as binary:
                    binary.write("#!/bin/sh\nexit 0\n")
                os.chmod(path, 0o755)

            with mock.patch.object(safebox_gui_state, "__file__", source_file):
                with mock.patch.dict(os.environ, {"PATH": path_dir, "SNAP": ""}):
                    self.assertEqual(
                        safebox_gui_state.resolve_bin("safebox-core"), release_bin
                    )
                    os.unlink(release_bin)
                    self.assertEqual(
                        safebox_gui_state.resolve_bin("safebox-core"), debug_bin
                    )
                    self.assertEqual(
                        safebox_gui_state.resolve_bin("safebox-setup"), path_setup
                    )

    def test_security_profiles_preserve_safe_audio_and_seccomp_defaults(self):
        expected = {
            "strict": ("rootfs", False, False),
            "balanced": ("host", False, False),
            "dev": ("rootfs", True, True),
        }
        for profile, (mode, network, share) in expected.items():
            with self.subTest(profile=profile):
                settings = safebox_gui_state.security_profile_settings(profile)
                self.assertEqual(settings["sandbox_mode"], mode)
                self.assertEqual(settings["network"], network)
                self.assertEqual(settings["shared_folder"], share)
                self.assertFalse(settings["audio"])
                self.assertTrue(settings["seccomp"])
        with self.assertRaises(ValueError):
            safebox_gui_state.security_profile_settings("unknown")

    def test_resource_monitor_formatting_and_cpu_sampling(self):
        self.assertEqual(safebox_gui_state.format_memory_usage(1024 * 1024), "1 MiB")
        self.assertEqual(
            safebox_gui_state.format_memory_usage(1024 * 1024 * 1024), "1.0 GiB"
        )
        self.assertIsNone(safebox_gui_state.format_memory_usage(-1))
        self.assertEqual(
            safebox_gui_state.calculate_cpu_usage_percent(1_000_000, 0, 1, 2),
            50.0,
        )
        self.assertEqual(
            safebox_gui_state.calculate_cpu_usage_percent(3_000_000, 0, 1, 1),
            100.0,
        )
        self.assertIsNone(
            safebox_gui_state.calculate_cpu_usage_percent(10, 20, 1, 1)
        )

    def test_watchdog_detects_missing_or_old_heartbeat_only_while_running(self):
        is_stale = safebox_gui_state.watchdog_is_stale
        self.assertFalse(is_stale({"running": False, "watchdog_age_secs": 30}))
        self.assertFalse(
            is_stale({"running": True, "watchdog_age_secs": 2}, enabled=False)
        )
        self.assertFalse(is_stale({"running": True, "watchdog_age_secs": 14}))
        self.assertTrue(is_stale({"running": True, "watchdog_age_secs": 15}))
        self.assertTrue(is_stale({"running": True, "watchdog_age_secs": None}))

    def test_status_refresh_runs_query_in_background_and_applies_on_idle(self):
        gui = safebox_gui.SafeBoxGUI.__new__(safebox_gui.SafeBoxGUI)
        gui._status_refresh_pending = False
        gui._status_data = {}
        gui._status_diagnostic = None
        idle_calls = []
        gui.GLib = type(
            "FakeGLib",
            (),
            {"idle_add": staticmethod(lambda *args: idle_calls.append(args))},
        )
        gui._update_status_labels = mock.Mock()
        gui._update_resource_monitor = mock.Mock()
        gui._query_core_status_with_diagnostic = mock.Mock(
            return_value=({"running": False}, None)
        )

        with mock.patch.object(safebox_gui.threading, "Thread") as thread_class:
            gui.refresh_status()

        thread_class.assert_called_once()
        thread_class.return_value.start.assert_called_once()
        self.assertTrue(thread_class.call_args.kwargs["daemon"])
        self.assertTrue(gui._status_refresh_pending)
        gui._update_status_labels.assert_called_once()

        worker = thread_class.call_args.kwargs["target"]
        worker()
        self.assertEqual(len(idle_calls), 1)
        self.assertIs(idle_calls[0][0].__self__, gui)
        self.assertIs(
            idle_calls[0][0].__func__,
            safebox_gui.SafeBoxGUI._finish_status_refresh,
        )
        self.assertEqual(idle_calls[0][1:], ({"running": False}, None))

        gui._finish_status_refresh(*idle_calls[0][1:])
        self.assertEqual(gui._status_data, {"running": False})
        self.assertFalse(gui._status_refresh_pending)


class TestSafeBoxConsoleErrorFormatting(unittest.TestCase):
    def test_error_line_detection(self):
        for line in (
            "[HATA] Xephyr not found",
            "[ERROR] Core exited",
            "[STDERR] permission denied",
            "✗ RootFS is missing",
        ):
            with self.subTest(line=line):
                self.assertTrue(safebox_gui.is_error_log_line(line))
        self.assertTrue(safebox_gui.is_error_log_line("command failed", is_error=True))
        self.assertFalse(safebox_gui.is_error_log_line("Sandbox ready"))


def find_rust_binary(name):
    for rel in (f"target/release/{name}", f"target/debug/{name}"):
        p = os.path.join(REPO_ROOT, rel)
        if os.path.isfile(p) and os.access(p, os.X_OK):
            return p
    return shutil.which(name)


class TestSafeBoxStaticAndPackaging(unittest.TestCase):
    def test_bash_syntax(self):
        scripts = [
            "usr/bin/safebox",
            "usr/share/safebox/guest-init",
            "usr/share/safebox/safebox-guest-blocker",
        ]
        for rel in scripts:
            path = os.path.join(REPO_ROOT, rel)
            res = subprocess.run(["bash", "-n", path], capture_output=True, text=True)
            self.assertEqual(res.returncode, 0, f"bash -n failed for {rel}: {res.stderr}")

    def test_python_compile(self):
        for rel in (
            "usr/share/safebox/safebox_gui.py",
            "usr/share/safebox/safebox_gui_state.py",
        ):
            py_compile.compile(os.path.join(REPO_ROOT, rel), doraise=True)

    def test_executable_permissions(self):
        exec_files = [
            "usr/bin/safebox",
            "usr/share/safebox/guest-init",
            "usr/share/safebox/safebox-guest-blocker",
            "usr/share/safebox/safebox_gui.py",
            "debian/rules",
        ]
        for rel in exec_files:
            path = os.path.join(REPO_ROOT, rel)
            self.assertTrue(os.access(path, os.X_OK), f"{rel} should be executable")

    def test_legacy_files_removed(self):
        for removed in (
            "usr/share/safebox/welcome.py",
            "usr/bin/safebox-core",
            "usr/bin/safebox-setup",
            "usr/share/safebox/seccomp_filter.py",
        ):
            self.assertFalse(
                os.path.exists(os.path.join(REPO_ROOT, removed)),
                f"Legacy file should be removed: {removed}",
            )

        with open(os.path.join(REPO_ROOT, "debian", "install"), encoding="utf-8") as fh:
            install_text = fh.read()
        for removed in ("welcome.py", "safebox-core", "safebox-setup", "seccomp_filter.py"):
            self.assertNotIn(removed, install_text)

    def test_debian_install_no_nested_dirs(self):
        with open(os.path.join(REPO_ROOT, "debian", "install"), encoding="utf-8") as fh:
            lines = [line.strip() for line in fh if line.strip() and not line.strip().startswith("#")]
        for line in lines:
            src, dst = line.split()
            if os.path.isdir(os.path.join(REPO_ROOT, src.rstrip("/"))):
                base = os.path.basename(src.rstrip("/"))
                self.assertNotEqual(
                    dst.rstrip("/").split("/")[-1],
                    base,
                    f"dh_install directory nesting bug in line: {line}",
                )

    def test_debian_control_and_rules(self):
        with open(os.path.join(REPO_ROOT, "debian", "control"), encoding="utf-8") as fh:
            control = fh.read()
        self.assertIn("Architecture: any", control)
        self.assertIn("cargo", control)
        self.assertIn("rustc", control)
        self.assertIn("${shlibs:Depends}", control)
        self.assertIn("pkexec | policykit-1", control)
        self.assertIn("x11-utils", control)
        self.assertIn("gir1.2-gtk-4.0", control)
        self.assertIn("gir1.2-adw-1", control)
        self.assertNotIn("gir1.2-gtk-3.0", control)

        with open(os.path.join(REPO_ROOT, "debian", "install"), encoding="utf-8") as fh:
            install_text = fh.read()
        self.assertIn("usr/share/safebox/safebox_gui_state.py /usr/share/safebox/", install_text)

        with open(os.path.join(REPO_ROOT, "debian", "rules"), encoding="utf-8") as fh:
            rules = fh.read()
        self.assertIn("cargo build --release --offline --locked --workspace", rules)
        self.assertIn("debian/safebox/usr/bin/safebox-core", rules)
        self.assertIn("debian/safebox/usr/bin/safebox-setup", rules)

    def test_desktop_svg_and_metainfo(self):
        desktop_files = glob.glob(os.path.join(REPO_ROOT, "usr", "share", "**", "*.desktop"), recursive=True)
        self.assertGreaterEqual(len(desktop_files), 7)
        for path in desktop_files:
            cp = configparser.ConfigParser(interpolation=None)
            cp.read(path, encoding="utf-8")
            self.assertIn("Desktop Entry", cp, f"Missing Desktop Entry in {path}")
            self.assertTrue(cp["Desktop Entry"].get("Exec"), f"Missing Exec in {path}")

        ET.parse(os.path.join(REPO_ROOT, "usr", "share", "icons", "hicolor", "scalable", "apps", "safebox.svg"))
        ET.parse(os.path.join(REPO_ROOT, "usr", "share", "metainfo", "com.winexe.safebox.metainfo.xml"))

        if shutil.which("appstreamcli"):
            res = subprocess.run(
                [
                    "appstreamcli",
                    "validate",
                    os.path.join(REPO_ROOT, "usr", "share", "metainfo", "com.winexe.safebox.metainfo.xml"),
                ],
                capture_output=True,
                text=True,
            )
            self.assertEqual(res.returncode, 0, f"appstreamcli validate failed:\n{res.stdout}\n{res.stderr}")

    def test_version_and_packaging_sync(self):
        with open(os.path.join(REPO_ROOT, "debian", "changelog"), encoding="utf-8") as fh:
            first_line = fh.readline().strip()
        match = re.match(r"safebox \((\d+\.\d+\.\d+)-", first_line)
        self.assertIsNotNone(match)
        expected_ver = match.group(1)

        with open(os.path.join(REPO_ROOT, "Cargo.toml"), encoding="utf-8") as fh:
            ws_toml = fh.read()
        self.assertIn("crates/safebox-core", ws_toml)
        self.assertIn("crates/safebox-setup", ws_toml)

        for crate in ("safebox-core", "safebox-setup"):
            with open(os.path.join(REPO_ROOT, "crates", crate, "Cargo.toml"), encoding="utf-8") as fh:
                self.assertIn(f'version = "{expected_ver}"', fh.read())

        with open(os.path.join(REPO_ROOT, "Cargo.lock"), encoding="utf-8") as fh:
            lock_text = fh.read()
        self.assertIn(f'version = "{expected_ver}"', lock_text)

        with open(os.path.join(REPO_ROOT, "packaging", "arch", "PKGBUILD"), encoding="utf-8") as fh:
            self.assertIn(f"pkgver={expected_ver}", fh.read())

        with open(os.path.join(REPO_ROOT, "snap", "snapcraft.yaml"), encoding="utf-8") as fh:
            snap_text = fh.read()
        self.assertIn(f"version: '{expected_ver}'", snap_text)
        self.assertIn("license: MIT", snap_text)
        self.assertIn("Cinnamon 2D", snap_text)
        self.assertIn("confinement: classic", snap_text)
        self.assertIn("crates/safebox-core", snap_text)
        self.assertIn("crates/safebox-setup", snap_text)
        for excluded in ("-crates", "-Cargo.toml", "-Cargo.lock", "-target"):
            self.assertIn(excluded, snap_text)
        self.assertNotIn("extensions:", snap_text)
        self.assertNotIn("plugs:", snap_text)

        with open(os.path.join(REPO_ROOT, "README.md"), encoding="utf-8") as fh:
            self.assertIn(f"Release-v{expected_ver}", fh.read())
        with open(os.path.join(REPO_ROOT, "debian", "copyright"), encoding="utf-8") as fh:
            self.assertIn("License: MIT", fh.read())

    def test_runtime_safety_invariants(self):
        for rel in (
            "usr/bin/safebox",
            "usr/share/safebox/guest-init",
            "usr/share/safebox/safebox-guest-blocker",
        ):
            with open(os.path.join(REPO_ROOT, rel), encoding="utf-8") as fh:
                head = fh.read(512)
            self.assertIn("set -euo pipefail", head, f"{rel} missing set -euo pipefail")

        with open(os.path.join(REPO_ROOT, "crates", "safebox-core", "src", "main.rs"), encoding="utf-8") as fh:
            core_text = fh.read()
        self.assertIn("--unshare-cgroup-try", core_text)
        self.assertIn("-nolisten", core_text)

        with open(os.path.join(REPO_ROOT, "usr", "share", "safebox", "guest-init"), encoding="utf-8") as fh:
            guest_text = fh.read()
        self.assertIn("--print-pid", guest_text)
        self.assertIn("trap cleanup_guest EXIT INT TERM", guest_text)

        with open(os.path.join(REPO_ROOT, "usr", "share", "safebox", "safebox_gui.py"), encoding="utf-8") as fh:
            gui_text = fh.read()
        self.assertNotIn("subprocess.run(cmd, timeout=", gui_text)
        self.assertIn("Adw.NavigationSplitView", gui_text)
        self.assertIn("Adw.PreferencesGroup", gui_text)
        self.assertIn("Adw.SpinRow", gui_text)
        self.assertIn("query_core_status", gui_text)
        self.assertIn("_allowed_cpu_count", gui_text)
        self.assertNotIn('"/var/lib/safebox/rootfs/.safebox-rootfs-complete"', gui_text)
        self.assertIn('["pkexec", "safebox-setup", "--yes"]', gui_text)
        self.assertIn("query_core_status", gui_text)
        self.assertFalse(safebox_gui_state.DEFAULT_PERMISSIONS.network)
        self.assertFalse(safebox_gui_state.DEFAULT_PERMISSIONS.audio)
        self.assertFalse(safebox_gui_state.DEFAULT_PERMISSIONS.shared_folder)
        self.assertFalse(safebox_gui_state.DEFAULT_PERMISSIONS.hardware_acceleration)
        self.assertTrue(safebox_gui_state.DEFAULT_PERMISSIONS.seccomp)


class TestSafeBoxCLIAndGUI(unittest.TestCase):
    def test_safebox_core_input_validation_and_status_json(self):
        core = find_rust_binary("safebox-core")
        self.assertIsNotNone(core, "Rust safebox-core binary must be built before running tests")

        ver = subprocess.run([core, "--version"], capture_output=True, text=True)
        self.assertEqual(ver.returncode, 0)
        self.assertIn("safebox-core", ver.stdout)

        with tempfile.TemporaryDirectory() as td:
            env = os.environ.copy()
            env["HOME"] = os.path.join(td, "home")
            env["XDG_RUNTIME_DIR"] = os.path.join(td, "xdg")
            os.makedirs(env["HOME"], exist_ok=True)
            os.makedirs(env["XDG_RUNTIME_DIR"], exist_ok=True)

            bad_cases = [
                ["abc", "2", "1366x768", "1", "1", "1", "1"],
                ["4", "0", "1366x768", "1", "1", "1", "1"],
                ["4", "2", "invalid_res", "1", "1", "1", "1"],
                ["4", "2", "1366x768", "2", "1", "1", "1"],
                ["4", "2", "1366x768", "1", "1", "1", "9"],
                ["--unknown-flag"],
            ]
            for args in bad_cases:
                res = subprocess.run([core, *args], env=env, capture_output=True, text=True)
                self.assertEqual(res.returncode, 108, f"Expected 108 for {args}, got {res.returncode}")

            missing_rf_path = os.path.join(td, "missing_rootfs")
            missing_rf = subprocess.run(
                [
                    core,
                    "--mode",
                    "rootfs",
                    "--rootfs",
                    missing_rf_path,
                    "4",
                    "2",
                    "1366x768",
                    "1",
                    "1",
                    "1",
                    "1",
                ],
                env=env,
                capture_output=True,
                text=True,
            )
            self.assertEqual(missing_rf.returncode, 105)

            status_res = subprocess.run(
                [core, "status", "--json", "--rootfs", missing_rf_path],
                env=env,
                capture_output=True,
                text=True,
            )
            self.assertEqual(status_res.returncode, 0)
            payload = json.loads(status_res.stdout)
            self.assertFalse(payload["running"])
            self.assertFalse(payload["rootfs_ok"])
            self.assertIsInstance(payload["host_mode_ok"], bool)
            self.assertIsInstance(payload["host_mode_missing"], list)
            self.assertEqual(payload["host_mode_ok"], not payload["host_mode_missing"])
            self.assertEqual(payload["desktop"], "Cinnamon 2D")

            no_path_env = env.copy()
            no_path_env["PATH"] = ""
            standard_path_status = subprocess.run(
                [core, "status", "--json", "--rootfs", missing_rf_path],
                env=no_path_env,
                capture_output=True,
                text=True,
            )
            self.assertEqual(standard_path_status.returncode, 0)
            standard_path_payload = json.loads(standard_path_status.stdout)
            expected_missing = [
                name
                for name in ("bwrap", "Xephyr")
                if not any(
                    os.path.isfile(os.path.join(directory, name))
                    and os.access(os.path.join(directory, name), os.X_OK)
                    for directory in ("/usr/bin", "/bin")
                )
            ]
            self.assertEqual(standard_path_payload["host_mode_missing"], expected_missing)

            runtime_dir = os.path.join(env["XDG_RUNTIME_DIR"], "safebox")
            self.assertTrue(os.path.isdir(runtime_dir))

    def test_safebox_setup_flags_and_nonroot(self):
        setup = find_rust_binary("safebox-setup")
        self.assertIsNotNone(setup, "Rust safebox-setup binary must be built before running tests")

        help_res = subprocess.run([setup, "--help"], capture_output=True, text=True)
        self.assertEqual(help_res.returncode, 0)

        ver_res = subprocess.run([setup, "--version"], capture_output=True, text=True)
        self.assertEqual(ver_res.returncode, 0)
        self.assertIn("safebox-setup", ver_res.stdout)

        bad_flag = subprocess.run([setup, "--unknown-flag"], capture_output=True, text=True)
        self.assertEqual(bad_flag.returncode, 2)

        for distro in ("trixie", "noble\ndeb evil"):
            bad_distro = subprocess.run(
                [setup, "--distro", distro],
                capture_output=True,
                text=True,
            )
            self.assertEqual(bad_distro.returncode, 2)

        if os.geteuid() != 0:
            nonroot_res = subprocess.run([setup], capture_output=True, text=True)
            self.assertEqual(nonroot_res.returncode, 1)

    def test_guest_blocker(self):
        blocker = os.path.join(REPO_ROOT, "usr", "share", "safebox", "safebox-guest-blocker")
        res = subprocess.run([blocker], capture_output=True, text=True)
        self.assertEqual(res.returncode, 1)
        self.assertIn("İç içe sandbox", res.stdout)

    def test_gui_module_helpers_are_headless(self):
        probe_py = (
            "import os, sys, json, tempfile\n"
            f"sys.path.insert(0, {SHARE_DIR!r})\n"
            "import safebox_gui\n"
            "import safebox_gui_state\n"
            "assert 'gi' not in sys.modules\n"
            "assert os.path.basename(safebox_gui.resolve_bin('safebox-core')) == 'safebox-core'\n"
            "assert os.path.basename(safebox_gui.resolve_bin('safebox-setup')) == 'safebox-setup'\n"
            "assert safebox_gui._cpu_list_count('2-3,6,8-9') == 5\n"
            "assert safebox_gui._cpu_list_count('bad') is None\n"
            "assert safebox_gui._allowed_cpu_count() >= 1\n"
            "assert safebox_gui_state.translate('en', 'start') == 'Start Sandbox'\n"
            "assert safebox_gui_state.translate('tr', 'start') == 'Sanal Alanı Başlat'\n"
            "assert not safebox_gui_state.DEFAULT_PERMISSIONS.network\n"
            "assert not safebox_gui_state.DEFAULT_PERMISSIONS.audio\n"
            "assert not safebox_gui_state.DEFAULT_PERMISSIONS.shared_folder\n"
        )
        res = subprocess.run([sys.executable, "-c", probe_py], capture_output=True, text=True)
        self.assertEqual(res.returncode, 0, f"stderr={res.stderr}")

    def test_gui_state_version_and_localization(self):
        self.assertEqual(safebox_gui_state.get_app_version(), self._expected_package_version())
        self.assertEqual(
            set(safebox_gui_state.TRANSLATIONS["en"]),
            set(safebox_gui_state.TRANSLATIONS["tr"]),
        )
        self.assertEqual(safebox_gui_state.translate("en", "network"), "Network access")
        self.assertEqual(safebox_gui_state.translate("tr", "network"), "Ağ erişimi")
        self.assertEqual(safebox_gui_state.translate("en", "settings"), "Settings")
        self.assertEqual(safebox_gui_state.translate("tr", "settings"), "Ayarlar")
        self.assertEqual(safebox_gui_state.translate("en", "about"), "About")
        self.assertEqual(safebox_gui_state.translate("tr", "about"), "Hakkında")
        self.assertEqual(safebox_gui_state.translate("en", "high_impact"), "Expands access")
        self.assertEqual(
            safebox_gui_state.translate("tr", "high_impact"),
            "Erişim alanı genişler",
        )

    def _expected_package_version(self):
        with open(os.path.join(REPO_ROOT, "debian", "changelog"), encoding="utf-8") as fh:
            match = re.match(r"safebox \(([^)]+)\)", fh.readline())
        self.assertIsNotNone(match)
        return match.group(1).split("-", 1)[0]


if __name__ == "__main__":
    unittest.main()
