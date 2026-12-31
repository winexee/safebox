#!/usr/bin/env python3
# -*- coding: utf-8 -*-
"""Automated integration, packaging, and safety-invariant tests for SafeBox."""

import configparser
import glob
import hashlib
import json
import os
import py_compile
import re
import shutil
import stat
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
    def test_available_resolutions_drop_unsupported_modes_and_clamp_old_settings(self):
        self.assertEqual(
            safebox_gui_state.RESOLUTIONS,
            ("800x600", "1024x576", "1024x768", "1280x720", "1366x768", "1600x900", "1920x1080"),
        )
        available = safebox_gui_state.available_resolutions(1366, 669)
        self.assertEqual(available, ("800x600", "1024x576"))
        monitor_modes = safebox_gui_state.available_resolutions(1366, 669, (1366, 768))
        self.assertEqual(
            monitor_modes, ("800x600", "1024x576", "1024x768", "1280x720", "1366x768")
        )
        self.assertNotIn("1920x1080", monitor_modes)
        self.assertTrue(safebox_gui_state.resolution_exceeds_workarea("1280x720", 1366, 669))
        self.assertFalse(safebox_gui_state.resolution_exceeds_workarea("1024x576", 1366, 669))
        self.assertEqual(
            safebox_gui_state.fit_resolution_to_workarea("1920x1080", 1366, 669),
            "1024x576",
        )

    def test_sandbox_resolution_fits_workarea_without_breaking_standard_modes(self):
        fit = safebox_gui_state.fit_resolution_to_workarea
        self.assertEqual(fit("1280x720", 1366, 669), "1024x576")
        self.assertEqual(fit("1366x768", 1366, 669), "1024x576")
        self.assertEqual(fit("1280x720", 1600, 900), "1280x720")
        self.assertEqual(fit("800x600", 1366, 669), "800x600")
        self.assertEqual(fit("800x540", 1366, 669), "1024x576")

    def test_host_timezone_name_is_validated(self):
        with tempfile.TemporaryDirectory() as td:
            tzfile = os.path.join(td, "timezone")
            with open(tzfile, "w", encoding="utf-8") as fh:
                fh.write("Europe/Istanbul\n")
            self.assertEqual(
                safebox_gui_state.host_timezone_name({}, tzfile, os.path.join(td, "nolink")),
                "Europe/Istanbul",
            )
            with open(tzfile, "w", encoding="utf-8") as fh:
                fh.write("../../etc/passwd\n")
            self.assertIsNone(
                safebox_gui_state.host_timezone_name({}, tzfile, os.path.join(td, "nolink"))
            )
            self.assertEqual(
                safebox_gui_state.host_timezone_name({"TZ": "UTC"}, tzfile, "/nonexistent"),
                "UTC",
            )

    def test_host_memory_and_cpu_limits_are_detected_from_system(self):
        with tempfile.NamedTemporaryFile(mode="w", encoding="ascii") as meminfo:
            meminfo.write("MemTotal:        7478356 kB\n")
            meminfo.flush()
            memory_bytes = safebox_gui_state.total_memory_bytes(meminfo.name)
        self.assertEqual(memory_bytes, 7478356 * 1024)
        self.assertEqual(
            safebox_gui_state.available_ram_limits(memory_bytes),
            (1, 2, 3, 4, 6),
        )
        self.assertEqual(
            safebox_gui_state.available_ram_limits(4 * 1024**3),
            (1, 2, 3),
        )
        with mock.patch.object(safebox_gui_state.os, "cpu_count", return_value=8):
            with mock.patch.object(
                safebox_gui_state.os, "sched_getaffinity", return_value={0, 1}
            ):
                self.assertEqual(safebox_gui_state.allowed_cpu_count(), 2)

    def test_save_and_load_user_settings_from_xdg_config(self):
        with tempfile.TemporaryDirectory() as config_home:
            previous = os.environ.get("XDG_CONFIG_HOME")
            os.environ["XDG_CONFIG_HOME"] = config_home
            try:
                max_ram_gb = max(safebox_gui_state.available_ram_limits())
                expected = {
                    "language": "en",
                    "theme": "dark",
                    "cpu_limit": 1,
                    "ram_limit": max_ram_gb,
                    "ram_limit_mb": max_ram_gb * 1024,
                    "resolution": "1920x1080",
                    "start_fullscreen": False,
                    "sandbox_mode": "rootfs",
                    "desktop_environment": "xfce",
                    "watchdog_enabled": True,
                    "session_report_enabled": False,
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
            self.assertEqual(defaults["resolution"], "1024x576")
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
                "ram_limit": min(safebox_gui_state.available_ram_limits()),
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
            min_ram_gb = min(safebox_gui_state.available_ram_limits())
            self.assertEqual(
                loaded,
                {
                    "language": "en",
                    "theme": "light",
                    "cpu_limit": 1,
                    "ram_limit": min_ram_gb,
                    "ram_limit_mb": min_ram_gb * 1024,
                    "resolution": "1024x768",
                    "start_fullscreen": False,
                    "sandbox_mode": "host",
                    "desktop_environment": "xfce",
                    "watchdog_enabled": True,
                    "session_report_enabled": False,
                },
            )
            self.assertTrue(safebox_gui_state.save_user_settings(injected, config_home))
            with open(settings_path, encoding="utf-8") as settings_file:
                self.assertEqual(set(json.load(settings_file)), set(loaded))

    def test_desktop_environments_and_legacy_migration(self):
        self.assertEqual(safebox_gui_state.DESKTOP_ENVIRONMENTS, ("xfce",))
        with tempfile.TemporaryDirectory() as config_home:
            settings_dir = os.path.join(config_home, "safebox")
            os.makedirs(settings_dir)
            settings_path = os.path.join(settings_dir, "settings.json")
            for legacy in ("auto", "openbox", "icewm", "cinnamon", "cinnamon2d"):
                with open(settings_path, "w", encoding="utf-8") as settings_file:
                    json.dump({"desktop_environment": legacy}, settings_file)
                loaded = safebox_gui_state.load_user_settings(config_home)
                self.assertEqual(loaded["desktop_environment"], "xfce")
        self.assertTrue(
            safebox_gui_state.is_host_desktop_installed(
                "xfce", which=lambda name: "/usr/bin/xfce4-session" if name == "xfce4-session" else None
            )
        )
        self.assertFalse(
            safebox_gui_state.is_host_desktop_installed("xfce", which=lambda _name: None)
        )

    def test_default_mode_stays_rootfs_fail_closed_without_squashfs(self):
        with tempfile.TemporaryDirectory() as share_dir:
            self.assertFalse(safebox_gui_state.has_bundled_rootfs_squashfs(share_dir))
            self.assertEqual(
                safebox_gui_state.default_user_settings(share_dir)["sandbox_mode"],
                "rootfs",
            )
            sq_path = os.path.join(share_dir, "rootfs.squashfs")
            with open(sq_path, "wb") as fh:
                fh.write(b"CORRUPT_HEADER" + b"\x00" * 128)
            self.assertFalse(safebox_gui_state.has_bundled_rootfs_squashfs(share_dir))
            self.assertEqual(
                safebox_gui_state.default_user_settings(share_dir)["sandbox_mode"],
                "rootfs",
            )
            with open(sq_path, "wb") as fh:
                fh.write(b"hsqs" + b"\x00" * 128)
            self.assertEqual(
                safebox_gui_state.bundled_rootfs_squashfs_path(share_dir),
                sq_path,
            )
            self.assertEqual(
                safebox_gui_state.default_user_settings(share_dir)["sandbox_mode"],
                "rootfs",
            )

    def test_guest_init_sanitizes_host_env_and_preserves_desktop_fixes(self):
        guest_init_path = os.path.join(SHARE_DIR, "guest-init")
        with open(guest_init_path, "r", encoding="utf-8") as fh:
            content = fh.read()
        for expected in (
            "unset LD_LIBRARY_PATH LD_PRELOAD LD_AUDIT PYTHONPATH",
            'for _safebox_var in "${!SNAP@}" "${!FLATPAK@}"; do',
            'export PATH="/home/safebox/.local/bin:/usr/local/bin:/usr/bin:/bin"',
            'export PATH="/home/safebox/.local/bin:/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin"',
            'export XDG_DATA_DIRS="/usr/local/share:/usr/share"',
            'export XDG_CONFIG_DIRS="/etc/xdg"',
            "trust_default_desktop_files()",
            'export LANG="$guest_lang"',
            'export LC_MESSAGES="$guest_lang"',
        ):
            self.assertIn(expected, content)
        monitor_desktop = os.path.join(SHARE_DIR, "guest-apps", "monitor.desktop")
        with open(monitor_desktop, "r", encoding="utf-8") as fh:
            self.assertIn("Icon=org.xfce.taskmanager", fh.read())

    def test_profile_index_for_state_and_no_placeholder_label(self):
        for lang in ("en", "tr"):
            self.assertNotIn("security_profile_choose", safebox_gui_state.TRANSLATIONS[lang])
        self.assertEqual(
            safebox_gui_state.profile_index_for_state(
                sandbox_mode="rootfs", seccomp=True, network=False, audio=False, shared_folder=False
            ),
            0,
        )
        self.assertEqual(
            safebox_gui_state.profile_index_for_state(
                sandbox_mode="rootfs", seccomp=True, network=True, audio=True, shared_folder=False
            ),
            1,
        )
        self.assertEqual(
            safebox_gui_state.profile_index_for_state(
                sandbox_mode="rootfs",
                seccomp=True,
                network=True,
                audio=True,
                shared_folder=False,
                overlayfs=True,
            ),
            2,
        )
        self.assertEqual(
            safebox_gui_state.profile_index_for_state(
                sandbox_mode="rootfs", seccomp=False, network=False, audio=False, shared_folder=False
            ),
            0,
        )
        self.assertEqual(
            safebox_gui_state.profile_index_for_state(
                sandbox_mode="host", seccomp=True, network=False, audio=False, shared_folder=False
            ),
            0,
        )

    def test_start_sandbox_never_sends_host_when_rootfs_selected(self):
        captured = {}

        class _Switch:
            def __init__(self, active):
                self._active = active

            def get_active(self):
                return self._active

        class _Spin:
            def get_value(self):
                return 2

        class _Combo:
            def __init__(self, value, selected):
                self._value = value
                self._selected = selected

            def get_selected(self):
                return self._selected

        class _Btn:
            def set_sensitive(self, _flag):
                pass

        class _GLib:
            @staticmethod
            def idle_add(fn, *args):
                fn(*args)
                return 1

        class _FakeProc:
            stdout = []
            stderr = []

            def wait(self):
                return 0

        class _Stepper:
            def __init__(self, val):
                self._val = val

            def get_value(self):
                return self._val

        gui = safebox_gui.SafeBoxGUI.__new__(safebox_gui.SafeBoxGUI)
        gui.language = "tr"
        gui.selected_profile = "strict"
        gui._busy_starting = False
        gui._busy_importing = False
        gui._busy_installing = False
        gui._busy_stopping = False
        gui.screen_workarea = (1366, 669)
        gui.ram_stepper = _Stepper(4096)
        gui.cpu_combo = _Spin()
        gui.res_combo = _Combo("1280x720", 0)
        gui.chk_start_fullscreen = _Switch(False)
        gui.chk_net = _Switch(False)
        gui.chk_audio = _Switch(False)
        gui.chk_share = _Switch(False)
        gui.chk_seccomp = _Switch(True)
        gui.sandbox_mode_combo = _Combo("rootfs", safebox_gui_state.SANDBOX_MODES.index("rootfs"))
        gui.desktop_environment_combo = _Combo("xfce", 0)
        gui.btn_start = _Btn()
        gui.btn_import_file = _Btn()
        gui.GLib = _GLib()
        gui._combo_value = lambda row: row._value
        gui._update_status_labels = lambda: None
        gui._schedule_status_poll = lambda *_args: None
        gui.append_log = lambda *_args, **_kwargs: None
        gui.on_sandbox_finished = lambda rc: captured.setdefault("rc", rc)

        def fake_popen(cmd, **_kwargs):
            captured["cmd"] = list(cmd)
            return _FakeProc()

        class _SyncThread:
            def __init__(self, target, daemon=True):
                self._target = target

            def start(self):
                self._target()

            def join(self):
                pass

        with mock.patch.object(safebox_gui.subprocess, "Popen", side_effect=fake_popen):
            with mock.patch.object(safebox_gui.threading, "Thread", _SyncThread):
                gui.on_start_sandbox(None)

        cmd = captured["cmd"]
        mode_idx = cmd.index("--mode")
        self.assertEqual(cmd[mode_idx + 1], "rootfs")
        self.assertIn("--ram-mb", cmd)
        self.assertEqual(cmd[cmd.index("--ram-mb") + 1], "4096")
        self.assertIn("1024x576", cmd)
        self.assertNotIn("--fullscreen", cmd)

        # Fullscreen toggle must pass --fullscreen cleanly without breaking resolution selection.
        captured.clear()
        gui._busy_starting = False
        gui.chk_start_fullscreen = _Switch(True)
        with mock.patch.object(safebox_gui.subprocess, "Popen", side_effect=fake_popen):
            with mock.patch.object(safebox_gui.threading, "Thread", _SyncThread):
                gui.on_start_sandbox(None)
        self.assertIn("--fullscreen", captured["cmd"])

    def test_resource_stepper_clamping_and_ram_mb_bounds(self):
        # CPU stepper clamping
        self.assertEqual(safebox_gui_state.clamp_stepper_value("5", 1, 4, 2), (4, "above_max"))
        self.assertEqual(safebox_gui_state.clamp_stepper_value("0", 1, 4, 2), (1, "below_min"))
        self.assertEqual(safebox_gui_state.clamp_stepper_value("abc", 1, 4, 2), (2, "invalid"))
        self.assertEqual(safebox_gui_state.clamp_stepper_value("²", 1, 4, 2), (2, "invalid"))
        self.assertEqual(safebox_gui_state.clamp_stepper_value("2²", 1, 4, 2), (2, "invalid"))
        self.assertEqual(safebox_gui_state.clamp_stepper_value("3", 1, 4, 2), (3, None))
        self.assertEqual(
            safebox_gui_state.detect_active_security_profile(
                sandbox_mode="rootfs",
                seccomp=True,
                network=False,
                audio=False,
                shared_folder=False,
                strict_seccomp=True,
            ),
            "custom",
        )

        # RAM MB bounds & ~80% headroom warning
        eight_gib = 8 * 1024 * 1024 * 1024
        self.assertEqual(safebox_gui_state.ram_mb_bounds(memory_bytes=eight_gib), (512, 8192))
        self.assertIsNone(safebox_gui_state.ram_mb_exceeds_safe_headroom(4096, memory_bytes=eight_gib))
        self.assertEqual(
            safebox_gui_state.ram_mb_exceeds_safe_headroom(7000, memory_bytes=eight_gib),
            8192,
        )
        # Low-RAM compatibility (256 MB)
        small_ram = 384 * 1024 * 1024
        self.assertEqual(safebox_gui_state.ram_mb_bounds(memory_bytes=small_ram), (256, 384))

    def test_start_sandbox_requires_profile_selection_and_clipboard_bridge_modes(self):
        # 1. Starting without a selected profile must block launch and warn.
        logs = []
        shown = []
        gui = safebox_gui.SafeBoxGUI.__new__(safebox_gui.SafeBoxGUI)
        gui.language = "tr"
        gui.selected_profile = None
        gui._busy_starting = False
        gui._busy_installing = False
        gui._busy_stopping = False
        gui.append_log = lambda msg, is_error=False: logs.append((msg, is_error))
        gui._show_profile_required_dialog = lambda: shown.append(True)
        with mock.patch.object(safebox_gui.subprocess, "Popen") as popen_mock:
            gui.on_start_sandbox(None)
        popen_mock.assert_not_called()
        self.assertTrue(shown)
        self.assertTrue(any("profil" in msg.lower() for msg, _ in logs))

        # 2. Clipboard tool detection and 4-mode directional text sync.
        self.assertEqual(
            safebox_gui_state.detect_clipboard_tool(which=lambda _t: None),
            (None, None),
        )
        self.assertEqual(
            safebox_gui_state.detect_clipboard_tool(
                which=lambda t: "/usr/bin/xclip" if t == "xclip" else None
            ),
            ("xclip", "/usr/bin/xclip"),
        )

        boards = {":0": "host-initial", ":10": "guest-initial"}

        def make_bridge(mode):
            b = safebox_gui_state.TextClipboardBridge(
                mode=mode,
                guest_display=":10",
                guest_xauthority=None,
                host_display=":0",
                host_xauthority=None,
                tool_name="xclip",
                tool_path="/usr/bin/xclip",
            )
            b._read_text = lambda disp, _xa: boards.get(disp)

            def _write(disp, _xa, text):
                boards[disp] = text
                return True

            b._write_text = _write
            return b

        # off: no transfer
        off_b = make_bridge("off")
        self.assertFalse(off_b.sync_once())
        self.assertEqual(boards, {":0": "host-initial", ":10": "guest-initial"})

        # host_to_guest: host -> guest only
        h2g = make_bridge("host_to_guest")
        h2g._last_host = boards[":0"]
        boards[":0"] = "from-host"
        self.assertTrue(h2g.sync_once())
        self.assertEqual(boards[":10"], "from-host")
        boards[":10"] = "from-guest-ignored"
        self.assertFalse(h2g.sync_once())
        self.assertEqual(boards[":0"], "from-host")

        # guest_to_host: guest -> host only
        g2h = make_bridge("guest_to_host")
        g2h._last_guest = boards[":10"]
        boards[":10"] = "from-guest"
        self.assertTrue(g2h.sync_once())
        self.assertEqual(boards[":0"], "from-guest")
        boards[":0"] = "from-host-ignored"
        self.assertFalse(g2h.sync_once())
        self.assertEqual(boards[":10"], "from-guest")

        # 3. Hardening: _build_env clears inherited XAUTHORITY when None, and guest_to_host strips escape/BiDi/NUL.
        with mock.patch.dict(os.environ, {"XAUTHORITY": "/tmp/host-secret-xauth"}, clear=False):
            env_none = g2h._build_env(":10", None)
            self.assertEqual(env_none["DISPLAY"], ":10")
            self.assertNotIn("XAUTHORITY", env_none)
            env_set = g2h._build_env(":10", "/run/user/1000/safebox/Xauthority")
            self.assertEqual(env_set["XAUTHORITY"], "/run/user/1000/safebox/Xauthority")

        self.assertEqual(
            safebox_gui_state.sanitize_guest_clipboard_text(
                "ok\x1b[31mred\x1b[0m\x00\u202eevil\x1b]0;title\x07!"
            ),
            "okredevil!",
        )
        boards[":10"] = "safe\x1b[31m!\x00\u202e"
        self.assertTrue(g2h.sync_once())
        self.assertEqual(boards[":0"], "safe!")

        # bidirectional: both ways without echo loop
        bidi = make_bridge("bidirectional")
        bidi._last_host = boards[":0"]
        bidi._last_guest = boards[":10"]
        boards[":0"] = "bidi-host"
        self.assertTrue(bidi.sync_once())
        self.assertEqual(boards[":10"], "bidi-host")
        self.assertFalse(bidi.sync_once())
        boards[":10"] = "bidi-guest"
        self.assertTrue(bidi.sync_once())
        self.assertEqual(boards[":0"], "bidi-guest")
        self.assertFalse(bidi.sync_once())

    def test_host_mode_notice_visibility_and_copy(self):
        class _Notice:
            def __init__(self):
                self.visible = False
                self.text = ""

            def set_visible(self, flag):
                self.visible = bool(flag)

            def set_text(self, text):
                self.text = text

        class _Switch:
            def __init__(self, active):
                self._active = active

            def get_active(self):
                return self._active

            def set_active(self, flag):
                self._active = bool(flag)

            def set_sensitive(self, _flag):
                pass

            def set_subtitle(self, _text):
                pass

        class _Combo:
            def __init__(self, selected):
                self._selected = selected
                self.subtitle = ""

            def get_selected(self):
                return self._selected

            def set_selected(self, idx):
                self._selected = idx

            def set_subtitle(self, text):
                self.subtitle = text

        gui = safebox_gui.SafeBoxGUI.__new__(safebox_gui.SafeBoxGUI)
        gui.language = "tr"
        gui._updating_settings = False
        gui.sandbox_mode_combo = _Combo(0)  # host
        gui.desktop_environment_combo = _Combo(0)  # xfce
        gui.profile_combo = _Combo(1)
        gui.chk_seccomp = _Switch(True)
        gui.chk_net = _Switch(False)
        gui.chk_audio = _Switch(False)
        gui.chk_share = _Switch(False)
        gui.host_mode_notice = _Notice()

        with mock.patch.object(safebox_gui, "is_host_desktop_installed", return_value=False):
            gui._update_permission_availability()
        self.assertTrue(gui.host_mode_notice.visible)
        self.assertIn("Openbox + tint2", gui.host_mode_notice.text)
        self.assertIn("/usr/share/applications", gui.host_mode_notice.text)

        gui.sandbox_mode_combo.set_selected(1)  # rootfs
        gui._update_permission_availability()
        self.assertFalse(gui.host_mode_notice.visible)

        gui.language = "en"
        gui.sandbox_mode_combo.set_selected(0)  # host
        with mock.patch.object(safebox_gui, "is_host_desktop_installed", return_value=False):
            gui._update_permission_availability()
        self.assertTrue(gui.host_mode_notice.visible)
        self.assertIn("Openbox + tint2", gui.host_mode_notice.text)
        self.assertIn("read-only", gui.host_mode_notice.text)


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

    def test_resolve_bin_setup_rejects_untrusted_path_when_installed(self):
        with tempfile.TemporaryDirectory() as temp_dir:
            installed_root = os.path.join(temp_dir, "installed")
            installed_file = os.path.join(
                installed_root, "usr", "share", "safebox", "safebox_gui_state.py"
            )
            fake_path_dir = os.path.join(temp_dir, "user-bin")
            os.makedirs(os.path.dirname(installed_file))
            os.makedirs(fake_path_dir)
            fake_setup = os.path.join(fake_path_dir, "safebox-setup")
            with open(fake_setup, "w", encoding="utf-8") as fh:
                fh.write("#!/bin/sh\nexit 0\n")
            os.chmod(fake_setup, 0o755)

            with mock.patch.object(safebox_gui_state, "__file__", installed_file):
                with mock.patch.dict(os.environ, {"PATH": fake_path_dir, "SNAP": ""}):
                    with mock.patch.object(
                        safebox_gui_state, "_is_trusted_root_executable", return_value=False
                    ):
                        self.assertEqual(
                            safebox_gui_state.resolve_bin("safebox-setup"), ""
                        )
                    with mock.patch.object(
                        safebox_gui_state,
                        "_is_trusted_root_executable",
                        side_effect=lambda p: p == "/usr/bin/safebox-setup",
                    ):
                        self.assertEqual(
                            safebox_gui_state.resolve_bin("safebox-setup"),
                            "/usr/bin/safebox-setup",
                        )

    def test_is_isolated_rootfs_root_mount_cases(self):
        import safebox_diagnostics

        check = safebox_diagnostics.is_isolated_rootfs_root_mount
        squashfuse_info = (
            "120 119 0:42 / / ro,nosuid,nodev - fuse.squashfuse squashfuse ro,user_id=1000\n"
        )
        extracted_info = (
            "121 119 8:2 /home/u/.local/share/safebox/rootfs-extracted / ro,relatime - ext4 /dev/sda2 rw\n"
        )
        setup_rootfs_info = (
            "122 119 8:2 /var/lib/safebox/rootfs / ro,relatime - ext4 /dev/sda2 rw\n"
        )
        host_leak_info = (
            "123 119 8:2 / / ro,relatime - ext4 /dev/sda2 rw\n"
        )
        rw_rootfs_info = (
            "124 119 0:42 / / rw,nosuid,nodev - fuse.squashfuse squashfuse rw\n"
        )

        self.assertTrue(check(squashfuse_info, "/usr/share/safebox/rootfs.squashfs"))
        self.assertTrue(check(extracted_info, "/usr/share/safebox/rootfs.squashfs"))
        self.assertTrue(check(setup_rootfs_info, "/var/lib/safebox/rootfs"))
        self.assertFalse(check(host_leak_info, "/usr/share/safebox/rootfs.squashfs"))
        self.assertFalse(check(rw_rootfs_info, "/usr/share/safebox/rootfs.squashfs"))

    def test_security_profiles_preserve_safe_audio_and_seccomp_defaults(self):
        expected = {
            "strict": ("rootfs", False, False, False, False, False, "off"),
            "balanced": ("rootfs", True, True, False, False, False, "off"),
            "dev": ("rootfs", True, True, False, True, False, "off"),
        }
        for profile, (mode, network, audio, share, overlayfs, sudo, clip) in expected.items():
            with self.subTest(profile=profile):
                settings = safebox_gui_state.security_profile_settings(profile)
                self.assertEqual(settings["sandbox_mode"], mode)
                self.assertEqual(settings["network"], network)
                self.assertEqual(settings["audio"], audio)
                self.assertEqual(settings["shared_folder"], share)
                self.assertEqual(settings["overlayfs"], overlayfs)
                self.assertEqual(settings["experimental_sudo"], sudo)
                self.assertEqual(settings["clipboard_mode"], clip)
                self.assertTrue(settings["seccomp"])
        with self.assertRaises(ValueError):
            safebox_gui_state.security_profile_settings("unknown")
        self.assertEqual(
            safebox_gui_state.detect_active_security_profile(
                sandbox_mode="rootfs",
                seccomp=True,
                network=False,
                audio=False,
                shared_folder=False,
            ),
            "strict",
        )
        self.assertEqual(
            safebox_gui_state.detect_active_security_profile(
                sandbox_mode="rootfs",
                seccomp=True,
                network=True,
                audio=True,
                shared_folder=False,
            ),
            "balanced",
        )
        self.assertEqual(
            safebox_gui_state.detect_active_security_profile(
                sandbox_mode="rootfs",
                seccomp=True,
                network=True,
                audio=True,
                shared_folder=False,
                overlayfs=True,
            ),
            "dev",
        )
        self.assertEqual(
            safebox_gui_state.detect_active_security_profile(
                sandbox_mode="host",
                seccomp=True,
                network=False,
                audio=False,
                shared_folder=False,
            ),
            "custom",
        )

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
        # Smoothing window holds prior sample for rapid sub-second refreshes
        pct0, sample0, hold0 = safebox_gui_state.next_cpu_sample_state(1_000_000, 10.0, None, 2)
        self.assertIsNone(pct0)
        self.assertEqual(sample0, (1_000_000, 10.0))
        self.assertFalse(hold0)

        pct_fast, sample_fast, hold_fast = safebox_gui_state.next_cpu_sample_state(
            1_200_000, 10.2, sample0, 2
        )
        self.assertIsNone(pct_fast)
        self.assertEqual(sample_fast, sample0)
        self.assertTrue(hold_fast)

        pct_next, sample_next, hold_next = safebox_gui_state.next_cpu_sample_state(
            3_000_000, 12.0, sample_fast, 2
        )
        self.assertEqual(pct_next, 50.0)
        self.assertEqual(sample_next, (3_000_000, 12.0))
        self.assertFalse(hold_next)

    def test_watchdog_detects_missing_or_old_heartbeat_only_while_running(self):
        is_stale = safebox_gui_state.watchdog_is_stale
        self.assertFalse(is_stale({"running": False, "watchdog_age_secs": 30}))
        self.assertFalse(
            is_stale({"running": True, "watchdog_age_secs": 2}, enabled=False)
        )
        self.assertFalse(is_stale({"running": True, "watchdog_age_secs": 14}))
        self.assertTrue(is_stale({"running": True, "watchdog_age_secs": 15}))
        self.assertTrue(is_stale({"running": True, "watchdog_age_secs": None}))

    def test_watchdog_hysteresis_distinguishes_engine_xephyr_and_frozen_desktop(self):
        assess = safebox_gui_state.assess_watchdog_health
        # Single transient engine spike enters 'checking' without tripping alert
        state, strikes, bad, reason = assess(
            {"running": True, "watchdog_age_secs": 15, "xephyr_alive": True},
            enabled=True,
            previous_strikes=0,
        )
        self.assertEqual((state, strikes, bad, reason), ("checking", 1, False, None))
        # Second consecutive poll confirms engine unresponsive
        state, strikes, bad, reason = assess(
            {"running": True, "watchdog_age_secs": 17, "xephyr_alive": True},
            enabled=True,
            previous_strikes=strikes,
        )
        self.assertEqual(
            (state, strikes, bad, reason),
            ("engine_unresponsive", 2, True, "status_unresponsive"),
        )
        # Engine alive + desktop frozen
        state, strikes, bad, reason = assess(
            {
                "running": True,
                "watchdog_age_secs": 1,
                "xephyr_alive": True,
                "desktop_responsive": False,
            },
            enabled=True,
            previous_strikes=1,
        )
        self.assertEqual(
            (state, strikes, bad, reason),
            ("desktop_unresponsive", 2, True, "status_desktop_unresponsive"),
        )
        # Dead Xephyr trips immediately without requiring 2 strikes
        state, strikes, bad, reason = assess(
            {"running": True, "watchdog_age_secs": 0, "xephyr_alive": False},
            enabled=True,
            previous_strikes=0,
        )
        self.assertEqual((state, bad, reason), ("xephyr_dead", True, "status_xephyr_dead"))
        # Startup grace (health_state == "starting") does not trip false degraded
        state, strikes, bad, reason = assess(
            {
                "running": True,
                "health_state": "starting",
                "engine_alive": True,
                "bwrap_alive": False,
                "xephyr_alive": True,
                "watchdog_age_secs": 0,
            },
            enabled=True,
            previous_strikes=0,
        )
        self.assertEqual((state, strikes, bad, reason), ("healthy", 0, False, None))

    def test_gui_watchdog_logs_transitions_once_and_never_auto_kills(self):
        gui = safebox_gui.SafeBoxGUI.__new__(safebox_gui.SafeBoxGUI)
        gui.language = "en"
        gui.watchdog_enabled = True
        gui._watchdog_strikes = 0
        gui._watchdog_state = "idle"
        gui._watchdog_unresponsive = False
        gui._watchdog_reason_key = None
        gui._status_data = {}
        gui.console_view = object()
        gui._stop_sandbox = mock.Mock()
        logs = []
        gui.append_log = lambda text, is_error=False: logs.append((text, is_error))

        frozen = {
            "running": True,
            "watchdog_age_secs": 1,
            "xephyr_alive": True,
            "desktop_responsive": False,
        }
        gui._advance_watchdog_state(frozen)
        self.assertEqual(logs, [])
        gui._advance_watchdog_state(frozen)
        gui._advance_watchdog_state(frozen)
        self.assertEqual(len(logs), 1)
        self.assertTrue(logs[0][1])
        self.assertIn("Desktop session unresponsive", logs[0][0])

        gui._advance_watchdog_state(
            {"running": True, "watchdog_age_secs": 0, "xephyr_alive": True, "desktop_responsive": True}
        )
        self.assertEqual(len(logs), 2)
        self.assertFalse(logs[1][1])
        gui._stop_sandbox.assert_not_called()

    def test_gui_import_file_preflight_validation(self):
        validate = safebox_gui_state.validate_import_file_candidate
        with tempfile.TemporaryDirectory() as td:
            small = os.path.join(td, "note '1'.txt")
            with open(small, "wb") as fh:
                fh.write(b"ok")
            self.assertEqual(validate(small, running=False), (True, None, {}))
            self.assertEqual(
                validate(small, running=True),
                (False, "import_file_running_error", {}),
            )
            self.assertEqual(
                validate(os.path.join(td, "missing"), running=False),
                (False, "import_file_invalid_error", {}),
            )
            self.assertEqual(
                validate(td, running=False),
                (False, "import_file_invalid_error", {}),
            )
            symlink_to_file = os.path.join(td, "link-to-note.txt")
            os.symlink(small, symlink_to_file)
            self.assertEqual(
                validate(symlink_to_file, running=False),
                (False, "import_file_invalid_error", {}),
            )
            dangling_symlink = os.path.join(td, "dangling-link.txt")
            os.symlink(os.path.join(td, "does-not-exist"), dangling_symlink)
            self.assertEqual(
                validate(dangling_symlink, running=False),
                (False, "import_file_invalid_error", {}),
            )
            fifo_path = os.path.join(td, "pipe.fifo")
            os.mkfifo(fifo_path)
            self.assertEqual(
                validate(fifo_path, running=False),
                (False, "import_file_invalid_error", {}),
            )
            oversized = os.path.join(td, "big.bin")
            with open(oversized, "wb") as fh:
                fh.write(b"12345")
            self.assertEqual(
                validate(oversized, running=False, max_bytes=4),
                (False, "import_file_too_large", {"name": "big.bin"}),
            )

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

        # Overlapping refresh call while pending does not start a second background query
        gui._status_refresh_pending = True
        with mock.patch.object(safebox_gui.threading, "Thread") as thread_class:
            gui.refresh_status()
        thread_class.assert_not_called()

    def test_adaptive_polling_skips_unchanged_idle_and_cancels_on_close(self):
        self.assertEqual(
            safebox_gui_state.poll_interval_seconds({"running": False}, busy=False),
            safebox_gui_state.IDLE_POLL_INTERVAL_SECONDS,
        )
        self.assertEqual(
            safebox_gui_state.poll_interval_seconds({"running": True}, busy=False),
            safebox_gui_state.ACTIVE_POLL_INTERVAL_SECONDS,
        )
        self.assertEqual(
            safebox_gui_state.poll_interval_seconds({"running": False}, busy=True),
            safebox_gui_state.ACTIVE_POLL_INTERVAL_SECONDS,
        )

        with tempfile.TemporaryDirectory() as td:
            rt = os.path.join(td, "rt")
            rootfs = os.path.join(td, "rootfs")
            os.makedirs(rt)
            os.makedirs(rootfs)
            fp1 = safebox_gui_state.idle_runtime_fingerprint(rt, rootfs)
            fp2 = safebox_gui_state.idle_runtime_fingerprint(rt, rootfs)
            self.assertEqual(fp1, fp2)

            idle_ok = {"running": False, "host_mode_ok": True, "rootfs_path": rootfs}
            self.assertTrue(
                safebox_gui_state.should_skip_idle_poll(
                    idle_ok,
                    busy=False,
                    diagnostic=None,
                    previous_fingerprint=fp1,
                    current_fingerprint=fp2,
                )
            )
            self.assertFalse(
                safebox_gui_state.should_skip_idle_poll(
                    idle_ok,
                    busy=True,
                    diagnostic=None,
                    previous_fingerprint=fp1,
                    current_fingerprint=fp2,
                )
            )
            self.assertFalse(
                safebox_gui_state.should_skip_idle_poll(
                    {"running": False, "host_mode_ok": False},
                    busy=False,
                    diagnostic=None,
                    previous_fingerprint=fp1,
                    current_fingerprint=fp2,
                )
            )

            with open(os.path.join(rt, "safebox-state.json"), "w", encoding="utf-8") as fh:
                fh.write("{}")
            fp3 = safebox_gui_state.idle_runtime_fingerprint(rt, rootfs)
            self.assertNotEqual(fp1, fp3)
            self.assertFalse(
                safebox_gui_state.should_skip_idle_poll(
                    idle_ok,
                    busy=False,
                    diagnostic=None,
                    previous_fingerprint=fp1,
                    current_fingerprint=fp3,
                )
            )

            timers = []
            removed = []
            next_id = 0

            def fake_timeout(secs, cb):
                nonlocal next_id
                next_id += 1
                timers.append((next_id, secs, cb))
                return next_id

            gui = safebox_gui.SafeBoxGUI.__new__(safebox_gui.SafeBoxGUI)
            gui._closing = False
            gui._poll_source_id = None
            gui._poll_interval_secs = None
            gui._last_idle_fingerprint = None
            gui._status_refresh_pending = False
            gui._status_data = {}
            gui._status_diagnostic = None
            gui._busy_starting = False
            gui._busy_importing = False
            gui._busy_installing = False
            gui._busy_stopping = False
            gui._update_status_labels = mock.Mock()
            gui._update_resource_monitor = mock.Mock()
            gui._advance_watchdog_state = mock.Mock()
            gui.GLib = type(
                "FakeGLib",
                (),
                {
                    "timeout_add_seconds": staticmethod(fake_timeout),
                    "source_remove": staticmethod(lambda sid: removed.append(sid) or True),
                },
            )
            gui.refresh_status = mock.Mock()

            with mock.patch.object(safebox_gui, "get_runtime_dir", return_value=rt):
                os.unlink(os.path.join(rt, "safebox-state.json"))
                gui._finish_status_refresh(idle_ok, None)
                self.assertEqual(timers[-1][1], safebox_gui_state.IDLE_POLL_INTERVAL_SECONDS)

                # Unchanged idle poll skips refresh_status()
                self.assertTrue(gui._poll_status())
                gui.refresh_status.assert_not_called()

                # External runtime file change invalidates fingerprint and refreshes
                with open(os.path.join(rt, "safebox-state.json"), "w", encoding="utf-8") as fh:
                    fh.write("{}")
                self.assertTrue(gui._poll_status())
                gui.refresh_status.assert_called_once()

                # Active session switches timer to 2s and always polls
                gui.refresh_status.reset_mock()
                gui._finish_status_refresh(
                    {"running": True, "host_mode_ok": True, "rootfs_path": rootfs},
                    None,
                )
                self.assertEqual(timers[-1][1], safebox_gui_state.ACTIVE_POLL_INTERVAL_SECONDS)
                self.assertIn(timers[0][0], removed)
                self.assertTrue(gui._poll_status())
                gui.refresh_status.assert_called_once()

                # Window close removes timer and stops polling
                gui.refresh_status.reset_mock()
                self.assertFalse(gui._on_window_close_request())
                self.assertIn(timers[-1][0], removed)
                self.assertFalse(gui._poll_status())
                gui.refresh_status.assert_not_called()

    def test_resource_monitor_surfaces_cgroup_v2_errors_and_logs_once(self):
        class FakeLabel:
            def __init__(self):
                self.text = ""

            def set_text(self, value):
                self.text = value

        gui = safebox_gui.SafeBoxGUI.__new__(safebox_gui.SafeBoxGUI)
        gui.language = "en"
        gui.cpu_usage_value = FakeLabel()
        gui.memory_usage_value = FakeLabel()
        gui.console_view = object()
        gui._last_cpu_sample = None
        gui._last_cpu_display = None
        gui._last_cgroup_error = None
        gui._last_cgroup_error_language = None
        logs = []
        gui.append_log = lambda text, is_error=False: logs.append((text, is_error))

        err_status = {
            "running": True,
            "cgroup_ok": False,
            "cgroup_error": "Cgroup v2 unified hierarchy (0::) is unavailable",
            "memory_usage_bytes": None,
            "cpu_usage_usec": None,
        }
        gui._update_resource_monitor(err_status)
        gui._update_resource_monitor(err_status)
        self.assertEqual(gui.memory_usage_value.text, "Cgroup v2 unavailable")
        self.assertEqual(gui.cpu_usage_value.text, "Cgroup v2 unavailable")
        self.assertEqual(len(logs), 1)
        self.assertTrue(logs[0][1])
        self.assertIn("0::", logs[0][0])

    def test_resource_monitor_language_switch_preserves_cpu_sample(self):
        class FakeLabel:
            def __init__(self):
                self.text = ""

            def set_text(self, value):
                self.text = value

        gui = safebox_gui.SafeBoxGUI.__new__(safebox_gui.SafeBoxGUI)
        gui.language = "tr"
        gui.cpu_usage_value = FakeLabel()
        gui.memory_usage_value = FakeLabel()
        gui.console_view = object()
        gui._last_cpu_sample = (1_000_000, 1.0)
        gui._last_cpu_display = "12.5%"
        gui._last_cgroup_error = None
        gui._last_cgroup_error_language = None
        gui.append_log = lambda *_args, **_kwargs: None

        status = {
            "running": True,
            "cgroup_ok": True,
            "memory_usage_bytes": 4 * 1024 * 1024,
            "cpu_usage_usec": 1_000_000,
            "cpu_cores": 2,
        }
        gui.language = "en"
        gui._update_resource_monitor(status, resample_cpu=False)
        self.assertEqual(gui.cpu_usage_value.text, "12.5%")
        self.assertEqual(gui._last_cpu_sample, (1_000_000, 1.0))

    def test_diagnostics_host_mode_and_bilingual_output(self):
        sys.path.insert(0, SHARE_DIR)
        import safebox_diagnostics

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
            query_status_fn=lambda: {
                "running": False,
                "mode": "host",
                "rootfs_ok": False,
                "host_mode_ok": True,
                "host_mode_missing": [],
            },
            find_pid_fn=lambda **_kw: None,
            log_fn=logs.append,
            on_complete_fn=lambda: completed.append(True),
        )
        self.assertEqual(completed, [True])
        joined = "\n".join(logs)
        self.assertIn("Instant Host Mode: bwrap and Xephyr ready", joined)
        self.assertIn("Sandbox Runtime: FAIL (No active running session)", joined)
        self.assertIn("[RESULT] PASS: 1 | FAIL: 1", joined)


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
        for non_error in (
            "[INFO] systemd-run: Running as unit: safebox-app.scope",
            "[WARN] Xephyr: _XSERVTransmkdir: Owner of /tmp/.X11-unix should be set to root",
            "[BİLGİ] Xephyr penceresi kapatıldı.",
            "[UYARI] Masaüstü yanıt vermiyor.",
            "[MİSAFİR] thunar: Failed to register",
        ):
            with self.subTest(non_error=non_error):
                self.assertFalse(safebox_gui.is_error_log_line(non_error, is_error=True))


class TestSafeBoxErrorDialogs(unittest.TestCase):
    class FakeMessageDialog:
        def __init__(self, **kwargs):
            self.kwargs = kwargs
            self.handlers = {}
            self.buttons = []
            self.presented = False
            self.destroyed = False

        def add_button(self, label, response):
            self.buttons.append((label, response))

        def connect(self, signal, callback):
            self.handlers[signal] = callback

        def present(self):
            self.presented = True

        def destroy(self):
            self.destroyed = True

    def make_gui(self, dialogs):
        from types import SimpleNamespace

        gui = safebox_gui.SafeBoxGUI.__new__(safebox_gui.SafeBoxGUI)
        gui.window = object()
        gui.language = "en"
        gui.Adw = SimpleNamespace()
        gui.Gtk = SimpleNamespace(
            MessageDialog=self.FakeMessageDialog,
            MessageType=SimpleNamespace(ERROR="error"),
            ButtonsType=SimpleNamespace(CLOSE="close", NONE="none"),
            ResponseType=SimpleNamespace(CANCEL="cancel", ACCEPT="accept"),
        )
        gui.btn_start = mock.Mock()
        gui._busy_starting = True
        gui._busy_importing = True
        gui.append_log = mock.Mock()
        gui.refresh_status = mock.Mock()
        gui._update_status_labels = mock.Mock()

        def add_dialog(**kwargs):
            dialog = self.FakeMessageDialog(**kwargs)
            dialogs.append(dialog)
            return dialog

        gui.Gtk.MessageDialog = add_dialog
        return gui

    def test_nonzero_exit_shows_bounded_dialog_on_legacy_gtk_fallback(self):
        dialogs = []
        gui = self.make_gui(dialogs)
        with tempfile.TemporaryDirectory() as home:
            log_path = os.path.join(
                home, ".local", "share", "safebox", "safebox-engine.log"
            )
            os.makedirs(os.path.dirname(log_path))
            with open(log_path, "w", encoding="utf-8") as engine_log:
                engine_log.write("=== [new session] ===\n")
                engine_log.write("[ERROR] bwrap: " + ("x" * 5000) + "\n")

            with mock.patch.dict(os.environ, {"HOME": home}):
                gui.on_sandbox_finished(107)

        self.assertEqual(len(dialogs), 1)
        dialog = dialogs[0]
        self.assertTrue(dialog.presented)
        self.assertIn("107", dialog.kwargs["secondary_text"])
        self.assertLessEqual(len(dialog.kwargs["secondary_text"]), 1800)
        self.assertNotIn("\x1b", dialog.kwargs["secondary_text"])
        self.assertTrue(gui.btn_start.set_sensitive.called)

    def test_user_stop_143_suppresses_error_dialog_and_resets_start_button(self):
        dialogs = []
        gui = self.make_gui(dialogs)
        gui._stop_requested = True
        gui.on_sandbox_finished(143)
        self.assertEqual(dialogs, [])
        self.assertFalse(gui._stop_requested)
        self.assertFalse(gui._busy_starting)
        gui.btn_start.set_sensitive.assert_called_with(True)
        gui.btn_start.set_label.assert_called_with(
            safebox_gui_state.translate("en", "start")
        )
        gui.append_log.assert_called_with(
            safebox_gui_state.translate("en", "sandbox_stopped_by_user_log")
        )

    def test_empty_engine_log_uses_safe_fallback_and_other_exit_code_still_pops_up(self):
        dialogs = []
        gui = self.make_gui(dialogs)
        with tempfile.TemporaryDirectory() as home:
            log_path = os.path.join(
                home, ".local", "share", "safebox", "safebox-engine.log"
            )
            os.makedirs(os.path.dirname(log_path))
            with open(log_path, "w", encoding="utf-8"):
                pass

            with mock.patch.dict(os.environ, {"HOME": home}):
                gui.on_sandbox_finished(37)

        self.assertEqual(len(dialogs), 1)
        self.assertTrue(dialogs[0].presented)
        self.assertIn("37", dialogs[0].kwargs["secondary_text"])
        self.assertIn("Check the session log", dialogs[0].kwargs["secondary_text"])

    def test_error_display_strips_terminal_controls_and_reads_a_bounded_log_tail(self):
        unsafe = "\x1b[31m" + ("x" * 1000) + "\x1b[0m\n\x00"
        safe = safebox_gui.safe_display_text(unsafe)
        self.assertLessEqual(len(safe), safebox_gui._MAX_ERROR_LINE_CHARS)
        self.assertNotIn("\x1b", safe)
        self.assertNotIn("\x00", safe)
        self.assertNotIn("\n", safe)

        with tempfile.NamedTemporaryFile() as engine_log:
            engine_log.write(b"old-session\n" + (b"x" * 70000))
            engine_log.write(b"\n=== [latest session] ===\n[ERROR] bwrap: failed\n")
            engine_log.flush()
            lines, error = safebox_gui.read_recent_engine_log(engine_log.name)

        self.assertIsNone(error)
        self.assertIn("=== [latest session] ===", lines)
        self.assertIn("[ERROR] bwrap: failed", lines)
        self.assertNotIn("old-session", lines)

    def test_rootfs_prompt_uses_gtk_fallback_with_setup_action(self):
        dialogs = []
        gui = self.make_gui(dialogs)
        gui._on_rootfs_dialog_response = mock.Mock()

        gui._show_rootfs_dialog()

        dialog = dialogs[0]
        self.assertTrue(dialog.presented)
        self.assertEqual(
            dialog.buttons,
            [("Cancel", "cancel"), ("Set up", "accept")],
        )
        dialog.handlers["response"](dialog, "accept")
        self.assertTrue(dialog.destroyed)
        gui._on_rootfs_dialog_response.assert_called_once_with(dialog, "setup")

    def test_exit_105_resets_busy_starting_and_distinguishes_bundled_squashfs(self):
        dialogs = []
        gui = self.make_gui(dialogs)
        with mock.patch.object(safebox_gui, "has_bundled_rootfs_squashfs", return_value=False):
            gui.on_sandbox_finished(105)
        self.assertFalse(gui._busy_starting)
        self.assertFalse(gui._busy_importing)
        self.assertEqual(len(dialogs), 1)
        self.assertIn("missing", dialogs[0].kwargs["text"].lower())

        dialogs_sq = []
        gui_sq = self.make_gui(dialogs_sq)
        with tempfile.TemporaryDirectory() as home:
            log_path = os.path.join(home, ".local", "share", "safebox", "safebox-engine.log")
            os.makedirs(os.path.dirname(log_path))
            with open(log_path, "w", encoding="utf-8") as fh:
                fh.write("=== [session] ===\n[HATA] unsquashfs başarısız oldu (no space)\n")
            with mock.patch.object(safebox_gui, "has_bundled_rootfs_squashfs", return_value=True):
                with mock.patch.dict(os.environ, {"HOME": home}):
                    gui_sq.on_sandbox_finished(105)
        self.assertFalse(gui_sq._busy_starting)
        self.assertFalse(gui_sq._busy_importing)
        self.assertEqual(len(dialogs_sq), 1)
        self.assertIn("105", dialogs_sq[0].kwargs["secondary_text"])
        self.assertIn("unsquashfs", dialogs_sq[0].kwargs["secondary_text"])


def find_rust_binary(name):
    for rel in (f"target/release/{name}", f"target/debug/{name}"):
        p = os.path.join(REPO_ROOT, rel)
        if os.path.isfile(p) and os.access(p, os.X_OK):
            return p
    return shutil.which(name)


class TestSafeBoxStaticAndPackaging(unittest.TestCase):
    def test_debian_install_includes_openbox_wallpaper(self):
        manifest_path = os.path.join(REPO_ROOT, "debian", "install")
        with open(manifest_path, encoding="utf-8") as manifest:
            self.assertIn(
                "usr/share/safebox/safebox-wallpaper.xbm /usr/share/safebox/",
                manifest.read(),
            )

    def test_openbox_wallpaper_bitmap_has_complete_xbm_data(self):
        bitmap_path = os.path.join(
            REPO_ROOT, "usr", "share", "safebox", "safebox-wallpaper.xbm"
        )
        with open(bitmap_path, encoding="ascii") as bitmap_file:
            bitmap = bitmap_file.read()
        width = int(re.search(r"_width\s+(\d+)", bitmap).group(1))
        height = int(re.search(r"_height\s+(\d+)", bitmap).group(1))
        data = bitmap.split("{", 1)[1].split("}", 1)[0]
        self.assertEqual(
            len(re.findall(r"0x[0-9a-fA-F]+", data)),
            ((width + 15) // 16 * 2) * height,
        )

    def test_bash_syntax(self):
        scripts = [
            "usr/bin/safebox",
            "usr/share/safebox/guest-init",
            "usr/share/safebox/safebox-guest-blocker",
            "scripts/build-rootfs.sh",
        ]
        for rel in scripts:
            path = os.path.join(REPO_ROOT, rel)
            res = subprocess.run(["bash", "-n", path], capture_output=True, text=True)
            self.assertEqual(res.returncode, 0, f"bash -n failed for {rel}: {res.stderr}")

    def test_python_compile(self):
        for rel in (
            "usr/share/safebox/safebox_gui.py",
            "usr/share/safebox/safebox_gui_state.py",
            "usr/share/safebox/safebox_diagnostics.py",
            "tests/test_safebox.py",
            "tests/test_sandbox_integration.py",
            "tests/check_version_consistency.py",
            "tests/gui_smoke.py",
        ):
            py_compile.compile(os.path.join(REPO_ROOT, rel), doraise=True)

    def test_executable_permissions(self):
        exec_files = [
            "usr/bin/safebox",
            "usr/share/safebox/guest-init",
            "usr/share/safebox/safebox-guest-blocker",
            "usr/share/safebox/safebox_gui.py",
            "debian/rules",
            "packaging/arch/update-checksum.sh",
            "tests/check_version_consistency.py",
            "tests/gui_smoke.py",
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
        self.assertIn("dbus-daemon", control)
        self.assertIn("Suggests: debootstrap", control)
        self.assertIn("x11-utils", control)
        self.assertIn("fuse3", control)
        self.assertIn("gir1.2-gtk-4.0", control)
        self.assertIn("gir1.2-adw-1", control)
        self.assertNotIn("gir1.2-gtk-3.0", control)

        with open(os.path.join(REPO_ROOT, "debian", "install"), encoding="utf-8") as fh:
            install_text = fh.read()
        self.assertIn("usr/share/safebox/safebox_gui_state.py /usr/share/safebox/", install_text)
        self.assertIn("usr/share/safebox/safebox_diagnostics.py /usr/share/safebox/", install_text)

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
                    "--no-net",
                    os.path.join(REPO_ROOT, "usr", "share", "metainfo", "com.winexe.safebox.metainfo.xml"),
                ],
                capture_output=True,
                text=True,
            )
            self.assertEqual(res.returncode, 0, f"appstreamcli validate failed:\n{res.stdout}\n{res.stderr}")

    def test_version_and_packaging_sync(self):
        tests_dir = os.path.dirname(os.path.abspath(__file__))
        if tests_dir not in sys.path:
            sys.path.insert(0, tests_dir)
        import check_version_consistency

        expected_ver, versions = check_version_consistency.check_versions(REPO_ROOT)
        self.assertEqual(len(versions), 11)

        with open(os.path.join(REPO_ROOT, "Cargo.toml"), encoding="utf-8") as fh:
            ws_toml = fh.read()
        self.assertIn("crates/safebox-core", ws_toml)
        self.assertIn("crates/safebox-setup", ws_toml)

        with open(os.path.join(REPO_ROOT, "packaging", "arch", "PKGBUILD"), encoding="utf-8") as fh:
            pkgbuild_text = fh.read()
        self.assertIn(f"pkgver={expected_ver}", pkgbuild_text)
        self.assertNotIn("sha256sums=('SKIP')", pkgbuild_text)
        self.assertRegex(pkgbuild_text, r"sha256sums=\('[0-9a-f]{64}'\)")
        for arch_dep in (
            "'gtk4'",
            "'libadwaita'",
            "'bubblewrap'",
            "'xorg-server-xephyr'",
            "'xorg-xlsclients'",
            "'dbus'",
            "'squashfuse:",
            "'squashfs-tools:",
        ):
            self.assertIn(arch_dep, pkgbuild_text)
        for pkg_target in (
            "/usr/bin/safebox-core",
            "/usr/bin/safebox-setup",
            "/usr/bin/safebox",
            "/usr/share/applications/safebox.desktop",
            "/usr/share/icons/hicolor/scalable/apps/safebox.svg",
            "/usr/share/metainfo/com.winexe.safebox.metainfo.xml",
        ):
            self.assertIn(pkg_target, pkgbuild_text)

        with open(os.path.join(REPO_ROOT, "snap", "snapcraft.yaml"), encoding="utf-8") as fh:
            snap_text = fh.read()
        self.assertIn(f"version: '{expected_ver}'", snap_text)
        self.assertIn("license: MIT", snap_text)
        self.assertIn("XFCE", snap_text)
        self.assertIn("confinement: classic", snap_text)
        self.assertIn("squashfuse", snap_text)
        self.assertIn("squashfs-tools", snap_text)
        self.assertIn("gir1.2-gtk-4.0", snap_text)
        self.assertIn("gir1.2-adw-1", snap_text)
        self.assertIn("libgtk-4-1", snap_text)
        self.assertIn("libadwaita-1-0", snap_text)
        self.assertNotIn("gir1.2-gtk-3.0", snap_text)
        self.assertIn("crates/safebox-core", snap_text)
        self.assertIn("crates/safebox-setup", snap_text)
        for excluded in ("-crates", "-Cargo.toml", "-Cargo.lock", "-target", "-scripts"):
            self.assertIn(excluded, snap_text)
        self.assertNotIn("extensions:", snap_text)
        self.assertNotIn("plugs:", snap_text)

        with open(os.path.join(REPO_ROOT, "README.md"), encoding="utf-8") as fh:
            self.assertIn(f"Release-v{expected_ver}", fh.read())
        with open(os.path.join(REPO_ROOT, "README.en.md"), encoding="utf-8") as fh:
            self.assertIn(f"Release-v{expected_ver}", fh.read())
        with open(os.path.join(REPO_ROOT, "debian", "copyright"), encoding="utf-8") as fh:
            self.assertIn("License: MIT", fh.read())

    def test_ci_and_release_workflows_cover_build_rootfs_and_deb_smoke(self):
        with open(os.path.join(REPO_ROOT, ".github", "workflows", "ci.yml"), encoding="utf-8") as fh:
            ci_text = fh.read()
        self.assertGreaterEqual(ci_text.count("scripts/build-rootfs.sh"), 6)

        with open(os.path.join(REPO_ROOT, ".github", "workflows", "release.yml"), encoding="utf-8") as fh:
            release_text = fh.read()
        self.assertIn("dpkg-deb -f \"$deb_file\" Depends", release_text)
        self.assertIn("fuse3", release_text)
        self.assertIn("safebox-core status --json", release_text)
        self.assertIn("safebox_latest_amd64.deb", release_text)

    def test_build_rootfs_security_updates_and_ci_hardening(self):
        import re

        with open(os.path.join(REPO_ROOT, "scripts", "build-rootfs.sh"), encoding="utf-8") as fh:
            build_sh = fh.read()
        for required in (
            'SUITE="bookworm"',
            "https://deb.debian.org/debian-security",
            "signed-by=",
            "%s-updates main",
            "%s-security main",
            "unstable|sid",
            "run_in_chroot apt-get upgrade -y --no-install-recommends",
            "safebox-rootfs-build.info",
            "safebox-rootfs-manifest.txt",
            "--manifest-output",
            "Required APT security/updates entry missing from /etc/apt/sources.list",
        ):
            self.assertIn(required, build_sh, f"Missing {required!r} in scripts/build-rootfs.sh")

        # Verify suite_has_security_updates logic directly under bash for bookworm, trixie, sid, unstable
        suite_check = subprocess.run(
            [
                "bash",
                "-c",
                "eval \"$(sed -n '/^suite_has_security_updates()/,/^}/p' scripts/build-rootfs.sh)\"; "
                "suite_has_security_updates bookworm && "
                "suite_has_security_updates trixie && "
                "! suite_has_security_updates sid && "
                "! suite_has_security_updates unstable",
            ],
            cwd=REPO_ROOT,
            capture_output=True,
            text=True,
        )
        self.assertEqual(suite_check.returncode, 0, suite_check.stderr)

        with open(os.path.join(REPO_ROOT, ".github", "workflows", "ci.yml"), encoding="utf-8") as fh:
            ci_text = fh.read()
        self.assertRegex(ci_text, r"(?m)^permissions:\s*\n\s+contents:\s*read\b")
        self.assertRegex(ci_text, r"(?m)^  msrv:\s*$")
        self.assertIn("1.82.0", ci_text)
        for line in ci_text.splitlines():
            m = re.match(r"^\s*uses:\s*([^\s#]+)", line)
            if m and not m.group(1).startswith("./"):
                self.assertRegex(
                    m.group(1),
                    r"@[0-9a-f]{40}$",
                    f"Action in ci.yml must be pinned to 40-char commit SHA: {line}",
                )

        with open(os.path.join(REPO_ROOT, ".github", "workflows", "release.yml"), encoding="utf-8") as fh:
            rel_text = fh.read()
        self.assertIn("attestations: write", rel_text)
        self.assertIn("id-token: write", rel_text)
        self.assertIn("actions/attest-build-provenance@", rel_text)
        self.assertIn("--manifest-output", rel_text)
        self.assertIn("cargo-metadata.json", rel_text)
        self.assertIn("SHA256SUMS", rel_text)
        self.assertIn("id: pardus25", rel_text)
        self.assertIn("safebox_${VER}-1_pardus25_amd64.deb", rel_text)
        for line in rel_text.splitlines():
            m = re.match(r"^\s*uses:\s*([^\s#]+)", line)
            if m and not m.group(1).startswith("./"):
                self.assertRegex(
                    m.group(1),
                    r"@[0-9a-f]{40}$",
                    f"Action in release.yml must be pinned to 40-char commit SHA: {line}",
                )

    def test_purge_safebox_cache_handles_symlinks_and_rootfs_cache(self):
        with tempfile.TemporaryDirectory() as td:
            cache = os.path.join(td, "safebox")
            victim = os.path.join(td, "victim")
            os.makedirs(os.path.join(cache, "mock_proc"))
            os.makedirs(os.path.join(cache, "rootfs-extracted"))
            os.makedirs(os.path.join(cache, ".rootfs-extracted.tmp"))
            os.makedirs(victim)
            victim_file = os.path.join(victim, "keep.txt")
            with open(victim_file, "w", encoding="utf-8") as fh:
                fh.write("keep")
            sym_entry = os.path.join(cache, "mock_sys")
            os.symlink(victim, sym_entry)

            count = safebox_gui._purge_safebox_cache(cache)
            self.assertEqual(count, 4)
            self.assertFalse(os.path.lexists(sym_entry))
            self.assertTrue(os.path.isfile(victim_file))
            self.assertFalse(os.path.exists(os.path.join(cache, "rootfs-extracted")))
            self.assertFalse(os.path.exists(os.path.join(cache, ".rootfs-extracted.tmp")))

            sym_base = os.path.join(td, "sym_cache")
            os.symlink(victim, sym_base)
            with self.assertRaises(OSError):
                safebox_gui._purge_safebox_cache(sym_base)
            self.assertTrue(os.path.isfile(victim_file))

    def test_changelog_top_heading_rejects_unreleased(self):
        tests_dir = os.path.dirname(os.path.abspath(__file__))
        if tests_dir not in sys.path:
            sys.path.insert(0, tests_dir)
        import check_version_consistency

        current_version, _ = check_version_consistency.check_versions(REPO_ROOT)

        with tempfile.TemporaryDirectory() as td:
            for rel in (
                "debian/changelog",
                "packaging/arch/PKGBUILD",
                "README.md",
                "README.en.md",
            ):
                dst = os.path.join(td, rel)
                os.makedirs(os.path.dirname(dst), exist_ok=True)
                shutil.copyfile(os.path.join(REPO_ROOT, rel), dst)
            with open(os.path.join(td, "CHANGELOG.md"), "w", encoding="utf-8") as fh:
                fh.write(f"## Unreleased\n\n- draft\n\n# SafeBox v{current_version}\n")
            # Development branch allows '# Unreleased' above the matching release header,
            # while release tag validation (require_release_top=True) must reject it.
            dev_errors = check_version_consistency._collect_auxiliary_checks(
                td, current_version, require_release_top=False
            )
            self.assertEqual(dev_errors, [], f"Unexpected dev-branch errors: {dev_errors}")
            rel_errors = check_version_consistency._collect_auxiliary_checks(
                td, current_version, require_release_top=True
            )
            self.assertTrue(
                any("top heading" in e for e in rel_errors),
                f"Expected release top heading error, got: {rel_errors}",
            )
            with open(os.path.join(td, "CHANGELOG.md"), "w", encoding="utf-8") as fh:
                fh.write(f"## Random Draft\n\n- bad\n\n# SafeBox v{current_version}\n")
            bad_errors = check_version_consistency._collect_auxiliary_checks(
                td, current_version, require_release_top=False
            )
            self.assertTrue(
                any("top heading" in e for e in bad_errors),
                f"Expected malformed top heading error, got: {bad_errors}",
            )

    def test_bash_scripts_shellcheck_and_snap_launcher_env(self):
        scripts = [
            os.path.join(REPO_ROOT, "usr", "bin", "safebox"),
            os.path.join(REPO_ROOT, "usr", "share", "safebox", "guest-init"),
            os.path.join(REPO_ROOT, "usr", "share", "safebox", "safebox-guest-blocker"),
            os.path.join(REPO_ROOT, "scripts", "build-rootfs.sh"),
            os.path.join(REPO_ROOT, "packaging", "arch", "update-checksum.sh"),
        ]
        for path in scripts:
            res = subprocess.run(["bash", "-n", path], capture_output=True, text=True)
            self.assertEqual(res.returncode, 0, f"bash -n failed for {path}: {res.stderr}")

        shellcheck = shutil.which("shellcheck")
        if shellcheck:
            res = subprocess.run([shellcheck, "--severity=style", *scripts], capture_output=True, text=True)
            self.assertEqual(res.returncode, 0, f"shellcheck failed:\n{res.stdout}\n{res.stderr}")

        with tempfile.TemporaryDirectory() as fake_snap:
            for rel in (
                "usr/share/safebox",
                "usr/share/glib-2.0/schemas",
                "usr/lib/x86_64-linux-gnu/girepository-1.0",
                "usr/lib/python3/dist-packages",
                "usr/bin",
            ):
                os.makedirs(os.path.join(fake_snap, rel), exist_ok=True)
            gui_stub = os.path.join(fake_snap, "usr/share/safebox/safebox_gui.py")
            with open(gui_stub, "w", encoding="utf-8") as fh:
                fh.write("# stub\n")
            py_stub = os.path.join(fake_snap, "usr/bin/python3")
            with open(py_stub, "w", encoding="utf-8") as fh:
                fh.write(
                    f"#!{sys.executable}\n"
                    "import json, os, sys\n"
                    "if len(sys.argv) >= 2 and sys.argv[1] == '-c':\n"
                    "    raise SystemExit(0)\n"
                    "print(json.dumps({\n"
                    "    'script': sys.argv[1] if len(sys.argv) > 1 else '',\n"
                    "    'GI_TYPELIB_PATH': os.environ.get('GI_TYPELIB_PATH', ''),\n"
                    "    'GSETTINGS_SCHEMA_DIR': os.environ.get('GSETTINGS_SCHEMA_DIR', ''),\n"
                    "    'XDG_DATA_DIRS': os.environ.get('XDG_DATA_DIRS', ''),\n"
                    "}))\n"
                )
            os.chmod(py_stub, 0o755)
            env = {
                "PATH": os.environ.get("PATH", "/usr/bin:/bin"),
                "SNAP": fake_snap,
                "SAFEBOX_PYTHON_BIN": py_stub,
            }
            probe = subprocess.run(
                [os.path.join(REPO_ROOT, "usr", "bin", "safebox")],
                env=env,
                capture_output=True,
                text=True,
            )
            self.assertEqual(probe.returncode, 0, probe.stderr)
            captured = json.loads(probe.stdout)
            self.assertEqual(captured["script"], gui_stub)
            self.assertIn(os.path.join(fake_snap, "usr/lib/x86_64-linux-gnu/girepository-1.0"), captured["GI_TYPELIB_PATH"])
            self.assertIn(os.path.join(fake_snap, "usr/share/glib-2.0/schemas"), captured["GSETTINGS_SCHEMA_DIR"])
            self.assertIn(os.path.join(fake_snap, "usr/share"), captured["XDG_DATA_DIRS"])

            temp_pkgbuild = os.path.join(fake_snap, "PKGBUILD")
            shutil.copyfile(os.path.join(REPO_ROOT, "packaging", "arch", "PKGBUILD"), temp_pkgbuild)
            tarball = os.path.join(fake_snap, "dummy.tar.gz")
            with open(tarball, "wb") as fh:
                fh.write(b"safebox-checksum-test")
            upd = subprocess.run(
                [
                    os.path.join(REPO_ROOT, "packaging", "arch", "update-checksum.sh"),
                    "--pkgbuild",
                    temp_pkgbuild,
                    "--tarball",
                    tarball,
                ],
                capture_output=True,
                text=True,
            )
            self.assertEqual(upd.returncode, 0, upd.stderr)
            with open(temp_pkgbuild, encoding="utf-8") as fh:
                self.assertRegex(fh.read(), r"sha256sums=\('[0-9a-f]{64}'\)")

    def test_runtime_safety_invariants(self):
        for rel in (
            "usr/bin/safebox",
            "usr/share/safebox/guest-init",
            "usr/share/safebox/safebox-guest-blocker",
        ):
            with open(os.path.join(REPO_ROOT, rel), encoding="utf-8") as fh:
                head = fh.read(512)
            self.assertIn("set -euo pipefail", head, f"{rel} missing set -euo pipefail")

        core_src_dir = os.path.join(REPO_ROOT, "crates", "safebox-core", "src")
        core_texts = []
        for entry in sorted(os.listdir(core_src_dir)):
            if entry.endswith(".rs"):
                with open(os.path.join(core_src_dir, entry), encoding="utf-8") as fh:
                    core_texts.append(fh.read())
        core_text = "\n".join(core_texts)
        self.assertIn("--unshare-cgroup-try", core_text)
        self.assertIn("-nolisten", core_text)

        with open(os.path.join(REPO_ROOT, "usr", "share", "safebox", "guest-init"), encoding="utf-8") as fh:
            guest_text = fh.read()
        self.assertIn("--print-pid", guest_text)
        self.assertIn("trap cleanup_guest EXIT INT TERM", guest_text)

        with open(os.path.join(REPO_ROOT, "usr", "share", "safebox", "safebox_gui.py"), encoding="utf-8") as fh:
            gui_text = fh.read()
        self.assertNotIn("subprocess.run(cmd, timeout=", gui_text)
        self.assertIn("Adw.Leaflet", gui_text)
        self.assertIn("Adw.PreferencesGroup", gui_text)
        self.assertIn("_CenteredStepper", gui_text)
        self.assertIn("query_core_status", gui_text)
        self.assertIn("_allowed_cpu_count", gui_text)
        self.assertNotIn('"/var/lib/safebox/rootfs/.safebox-rootfs-complete"', gui_text)
        self.assertIn('resolve_bin("safebox-setup")', gui_text)
        self.assertIn('["pkexec", setup_bin, "--yes"]', gui_text)
        self.assertIn("get_clipboard().set(", gui_text)
        self.assertNotIn("get_clipboard().set_text(", gui_text)
        self.assertIn("Gtk.ScrolledWindow", gui_text)
        self.assertNotIn("window.safebox-main .background", gui_text)
        css = safebox_gui.APP_CSS
        self.assertIn("popover.background", css)
        self.assertIn("background-color: transparent", css)
        self.assertIn("box-shadow: none", css)
        self.assertIn("popover > contents", css)
        self.assertIn("window.safebox-main:not(.light) entry", css)
        self.assertNotIn("@define-color window_bg_color", css)
        self.assertNotIn("@define-color card_bg_color", css)
        self.assertNotIn("@define-color popover_bg_color", css)
        for theme_var in ("@sb_window_bg", "@sb_card_bg", "@sb_popover_bg"):
            self.assertIn(theme_var, css)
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
            self.assertEqual(payload["desktop"], "XFCE")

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
                for name in ("bwrap", "Xephyr", "dbus-daemon", "dbus-run-session")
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

    def test_webkit_flags_are_scoped_to_epiphany_only(self):
        guest_init_path = os.path.join(REPO_ROOT, "usr", "share", "safebox", "guest-init")
        with open(guest_init_path, encoding="utf-8") as fh:
            guest_init_text = fh.read()
        lines = guest_init_text.splitlines()

        webkit_lines = [
            (idx + 1, line)
            for idx, line in enumerate(lines)
            if "WEBKIT_DISABLE_SANDBOX_THIS_IS_DANGEROUS" in line
            or "WEBKIT_DISABLE_DMABUF_RENDERER" in line
        ]
        self.assertEqual(len(webkit_lines), 2, f"Expected epiphany exec + xdg-open unset lines, got: {webkit_lines}")
        _, wrapper_line = webkit_lines[0]
        _, xdg_unset_line = webkit_lines[1]
        self.assertNotIn("export ", wrapper_line)
        self.assertIn("exec env WEBKIT_DISABLE_SANDBOX_THIS_IS_DANGEROUS=1", wrapper_line)
        self.assertIn("WEBKIT_DISABLE_DMABUF_RENDERER=1", wrapper_line)
        self.assertIn('/usr/bin/${_epi_bin}', wrapper_line)
        self.assertEqual(
            xdg_unset_line.strip(),
            "unset WEBKIT_DISABLE_SANDBOX_THIS_IS_DANGEROUS WEBKIT_DISABLE_DMABUF_RENDERER",
        )
        self.assertIn("org.gnome.Epiphany.service", guest_init_text)
        self.assertIn("Exec=${_epi_dbus_bin} --gapplication-service", guest_init_text)
        self.assertIn('exec /usr/bin/xdg-open "$@"', guest_init_text)

        with tempfile.TemporaryDirectory() as td:
            local_bin = os.path.join(td, "local_bin")
            fake_usr_bin = os.path.join(td, "usr_bin")
            os.makedirs(local_bin)
            os.makedirs(fake_usr_bin)
            probe_body = (
                "#!/bin/sh\n"
                "printf 'SANDBOX=%s|DMABUF=%s|ARGS=%s\\n' "
                "\"${WEBKIT_DISABLE_SANDBOX_THIS_IS_DANGEROUS:-unset}\" "
                "\"${WEBKIT_DISABLE_DMABUF_RENDERER:-unset}\" "
                "\"$*\"\n"
            )
            for bin_name in ("epiphany", "xdg-open", "other-app"):
                p = os.path.join(fake_usr_bin, bin_name)
                with open(p, "w", encoding="utf-8") as fh:
                    fh.write(probe_body)
                os.chmod(p, 0o755)

            wrapper_src = os.path.join(local_bin, "epiphany")
            with open(wrapper_src, "w", encoding="utf-8") as fh:
                fh.write("#!/usr/bin/env sh\n")
                fh.write(
                    wrapper_line.replace("/usr/bin/${_epi_bin}", os.path.join(fake_usr_bin, "epiphany"))
                    .replace(r'"\$@"', '"$@"')
                    + "\n"
                )
            os.chmod(wrapper_src, 0o755)

            xdg_wrapper_src = os.path.join(local_bin, "xdg-open")
            with open(xdg_wrapper_src, "w", encoding="utf-8") as fh:
                fh.write("#!/usr/bin/env sh\n")
                fh.write(xdg_unset_line + "\n")
                fh.write(f'exec {os.path.join(fake_usr_bin, "xdg-open")} "$@"\n')
            os.chmod(xdg_wrapper_src, 0o755)

            clean_env = {"PATH": f"{local_bin}:{fake_usr_bin}:/usr/bin:/bin"}
            epi_res = subprocess.run(
                ["epiphany", "--gapplication-service"],
                env=clean_env,
                capture_output=True,
                text=True,
                check=True,
            )
            other_res = subprocess.run(["other-app"], env=clean_env, capture_output=True, text=True, check=True)
            child_env = clean_env | {
                "WEBKIT_DISABLE_SANDBOX_THIS_IS_DANGEROUS": "1",
                "WEBKIT_DISABLE_DMABUF_RENDERER": "1",
            }
            xdg_res = subprocess.run(
                ["xdg-open", "https://example.org"],
                env=child_env,
                capture_output=True,
                text=True,
                check=True,
            )
            self.assertEqual(epi_res.stdout.strip(), "SANDBOX=1|DMABUF=1|ARGS=--gapplication-service")
            self.assertEqual(other_res.stdout.strip(), "SANDBOX=unset|DMABUF=unset|ARGS=")
            self.assertEqual(xdg_res.stdout.strip(), "SANDBOX=unset|DMABUF=unset|ARGS=https://example.org")

    def test_gui_module_helpers_are_headless(self):
        probe_py = (
            "import os, sys, json, tempfile\n"
            f"sys.path.insert(0, {SHARE_DIR!r})\n"
            "import safebox_gui\n"
            "import safebox_gui_state\n"
            "import safebox_diagnostics\n"
            "assert 'gi' not in sys.modules\n"
            "assert os.path.basename(safebox_gui.resolve_bin('safebox-core')) == 'safebox-core'\n"
            "assert os.path.basename(safebox_gui.resolve_bin('safebox-setup')) == 'safebox-setup'\n"
            "assert safebox_gui._cpu_list_count('2-3,6,8-9') == 5\n"
            "assert safebox_gui._cpu_list_count('bad') is None\n"
            "assert safebox_gui._allowed_cpu_count() >= 1\n"
            "assert safebox_gui_state.translate('en', 'start') == 'Start'\n"
            "assert safebox_gui_state.translate('tr', 'start') == 'Başlat'\n"
            "assert not safebox_gui_state.DEFAULT_PERMISSIONS.network\n"
            "assert not safebox_gui_state.DEFAULT_PERMISSIONS.audio\n"
            "assert not safebox_gui_state.DEFAULT_PERMISSIONS.shared_folder\n"
        )
        res = subprocess.run([sys.executable, "-c", probe_py], capture_output=True, text=True)
        self.assertEqual(res.returncode, 0, f"stderr={res.stderr}")

    def test_gui_state_version_and_localization(self):
        with mock.patch.dict(
            os.environ, {"SNAP": "", "SNAP_NAME": "", "SNAP_VERSION": ""}
        ):
            self.assertEqual(safebox_gui_state.get_app_version(), self._expected_package_version())
            self.assertEqual(
                safebox_gui_state.get_app_version(metadata_paths=[]),
                safebox_gui_state.FALLBACK_APP_VERSION,
            )
        # Foreign Snap env (e.g. IDE/terminal Snap with SNAP_VERSION=2.41.2) must be ignored.
        with mock.patch.dict(
            os.environ, {"SNAP_NAME": "code", "SNAP_VERSION": "2.41.2"}
        ):
            self.assertEqual(
                safebox_gui_state.get_app_version(), self._expected_package_version()
            )
        with mock.patch.dict(
            os.environ, {"SNAP_NAME": "safebox", "SNAP_VERSION": "2.2.0"}
        ):
            self.assertEqual(safebox_gui_state.get_app_version(), "2.2.0")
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

    def test_default_desktop_launchers_trust_icon_and_locale(self):
        guest_apps_dir = os.path.join(REPO_ROOT, "usr", "share", "safebox", "guest-apps")
        monitor_desktop = os.path.join(guest_apps_dir, "monitor.desktop")
        with open(monitor_desktop, encoding="utf-8") as fh:
            monitor_text = fh.read()
        self.assertIn("Exec=xfce4-taskmanager", monitor_text)
        self.assertIn("Icon=org.xfce.taskmanager", monitor_text)

        with open(os.path.join(REPO_ROOT, "scripts", "build-rootfs.sh"), encoding="utf-8") as fh:
            rootfs_script = fh.read()
        self.assertRegex(rootfs_script, r"(?m)^\s+gvfs\s*$")
        self.assertRegex(rootfs_script, r"(?m)^\s+libglib2\.0-bin\s*$")
        self.assertIn("for required_bin in bash gio ", rootfs_script)

        with open(os.path.join(REPO_ROOT, "usr", "share", "safebox", "guest-init"), encoding="utf-8") as fh:
            guest_init_text = fh.read()
        self.assertIn('export LANG="$guest_lang"', guest_init_text)
        self.assertIn('export LC_ALL="$guest_lang"', guest_init_text)
        self.assertIn('export LC_MESSAGES="$guest_lang"', guest_init_text)
        self.assertIn("dbus-update-activation-environment LANG LC_ALL LC_MESSAGES", guest_init_text)
        self.assertIn("trust_default_desktop_files()", guest_init_text)
        self.assertIn("declare -f trust_default_desktop_files", guest_init_text)

        # Extract the exact trust_default_desktop_files function body from guest-init.
        func_match = re.search(
            r"(?ms)^trust_default_desktop_files\(\) \{\n.*?\n\}\n",
            guest_init_text,
        )
        self.assertIsNotNone(func_match, "trust_default_desktop_files() not found in guest-init")
        func_src = func_match.group(0)

        with tempfile.TemporaryDirectory() as tmp:
            fake_home = os.path.join(tmp, "home")
            fake_bin = os.path.join(tmp, "bin")
            store_path = os.path.join(tmp, "gio_store.json")
            os.makedirs(os.path.join(fake_home, "Desktop"), exist_ok=True)
            os.makedirs(os.path.join(fake_home, ".local", "share", "applications"), exist_ok=True)
            for idx in (2, 3, 4):
                os.makedirs(
                    os.path.join(fake_home, ".config", "xfce4", "panel", f"launcher-{idx}"),
                    exist_ok=True,
                )
            os.makedirs(fake_bin, exist_ok=True)

            expected_files = []
            # Copy all default guest-apps/*.desktop into Desktop with 0644 perms.
            for name in sorted(os.listdir(guest_apps_dir)):
                if name.endswith(".desktop"):
                    src = os.path.join(guest_apps_dir, name)
                    dst = os.path.join(fake_home, "Desktop", name)
                    shutil.copyfile(src, dst)
                    os.chmod(dst, 0o644)
                    expected_files.append(dst)
            self.assertGreaterEqual(len(expected_files), 6)

            # Simulate an /etc/skel/Desktop default launcher and a ~/.local/share/applications launcher.
            skel_desktop = os.path.join(fake_home, "Desktop", "skel-default.desktop")
            with open(skel_desktop, "w", encoding="utf-8") as fh:
                fh.write("[Desktop Entry]\nType=Application\nName=Skel\nExec=true\n")
            os.chmod(skel_desktop, 0o644)
            expected_files.append(skel_desktop)

            local_app = os.path.join(fake_home, ".local", "share", "applications", "default-local.desktop")
            with open(local_app, "w", encoding="utf-8") as fh:
                fh.write("[Desktop Entry]\nType=Application\nName=Local\nExec=true\n")
            os.chmod(local_app, 0o644)
            expected_files.append(local_app)

            # Simulate the 3 default XFCE panel launchers.
            for idx, fname in ((2, "terminal.desktop"), (3, "thunar.desktop"), (4, "firefox.desktop")):
                panel_file = os.path.join(
                    fake_home, ".config", "xfce4", "panel", f"launcher-{idx}", fname
                )
                with open(panel_file, "w", encoding="utf-8") as fh:
                    fh.write(f"[Desktop Entry]\nType=Application\nName={fname}\nExec=true\n")
                os.chmod(panel_file, 0o644)
                expected_files.append(panel_file)

            # Fake gio stub that persists metadata::xfce-exe-checksum to JSON and supports gio info.
            fake_gio = os.path.join(fake_bin, "gio")
            with open(fake_gio, "w", encoding="utf-8") as fh:
                fh.write(
                    f"#!{sys.executable}\n"
                    "import json, os, sys\n"
                    "store = os.environ['FAKE_GIO_STORE']\n"
                    "data = {}\n"
                    "if os.path.exists(store):\n"
                    "    with open(store, encoding='utf-8') as f:\n"
                    "        data = json.load(f)\n"
                    "args = sys.argv[1:]\n"
                    "if args and args[0] == 'set':\n"
                    "    if os.environ.get('FAKE_GIO_FAIL') == '1':\n"
                    "        sys.stderr.write('gio: simulated gvfs metadata failure\\n')\n"
                    "        raise SystemExit(1)\n"
                    "    # gio set -t string <path> <attr> <val>\n"
                    "    path, attr, val = args[3], args[4], args[5]\n"
                    "    data[path] = {attr: val}\n"
                    "    with open(store, 'w', encoding='utf-8') as f:\n"
                    "        json.dump(data, f)\n"
                    "    raise SystemExit(0)\n"
                    "if args and args[0] == 'info':\n"
                    "    path = args[-1]\n"
                    "    val = data.get(path, {}).get('metadata::xfce-exe-checksum')\n"
                    "    if val:\n"
                    "        print(f'  metadata::xfce-exe-checksum: {val}')\n"
                    "    raise SystemExit(0)\n"
                    "raise SystemExit(2)\n"
                )
            os.chmod(fake_gio, 0o755)

            run_env = os.environ.copy()
            run_env["HOME"] = fake_home
            run_env["PATH"] = f"{fake_bin}:{run_env.get('PATH', '/usr/bin:/bin')}"
            run_env["DBUS_SESSION_BUS_ADDRESS"] = "unix:path=/tmp/fake-dbus"
            run_env["FAKE_GIO_STORE"] = store_path
            run_env.pop("GIO_USE_VFS", None)

            res = subprocess.run(
                ["bash", "-c", f"set -euo pipefail\n{func_src}\ntrust_default_desktop_files\n"],
                env=run_env,
                capture_output=True,
                text=True,
            )
            self.assertEqual(res.returncode, 0, f"stderr={res.stderr}")

            with open(store_path, encoding="utf-8") as fh:
                recorded = json.load(fh)

            for path in expected_files:
                mode = stat.S_IMODE(os.stat(path).st_mode)
                self.assertEqual(mode, 0o755, f"Expected 0755 on {path}, got {oct(mode)}")
                with open(path, "rb") as fh:
                    digest = hashlib.sha256(fh.read()).hexdigest()
                self.assertIn(path, recorded, f"Default launcher missing from trust store: {path}")
                self.assertEqual(
                    recorded[path].get("metadata::xfce-exe-checksum"),
                    digest,
                    f"Checksum mismatch for {path}",
                )

            # Security rule: a later user-dropped .desktop file must NOT be trusted.
            later_file = os.path.join(fake_home, "Desktop", "downloaded-untrusted.desktop")
            with open(later_file, "w", encoding="utf-8") as fh:
                fh.write("[Desktop Entry]\nType=Application\nName=Evil\nExec=id\n")
            os.chmod(later_file, 0o644)
            self.assertNotIn(later_file, recorded)
            self.assertEqual(stat.S_IMODE(os.stat(later_file).st_mode), 0o644)

            # Error path: gio failure must be logged and must NOT be silently swallowed.
            fail_env = run_env.copy()
            fail_env["FAKE_GIO_FAIL"] = "1"
            fail_res = subprocess.run(
                ["bash", "-c", f"set -euo pipefail\n{func_src}\ntrust_default_desktop_files\n"],
                env=fail_env,
                capture_output=True,
                text=True,
            )
            self.assertNotEqual(fail_res.returncode, 0)
            self.assertIn("[WARN] Failed to trust default desktop launcher", fail_res.stderr)
            self.assertIn("simulated gvfs metadata failure", fail_res.stderr)

            # Live gvfsd-metadata + gio verification when available on host.
            gio_bin = shutil.which("gio")
            dbus_run_bin = shutil.which("dbus-run-session")
            has_gvfs_meta = any(
                os.access(p, os.X_OK)
                for p in ("/usr/libexec/gvfsd-metadata", "/usr/lib/gvfs/gvfsd-metadata")
            )
            if gio_bin and dbus_run_bin and has_gvfs_meta:
                live_home = os.path.join(tmp, "live_home")
                os.makedirs(os.path.join(live_home, "Desktop"), exist_ok=True)
                os.makedirs(os.path.join(live_home, ".local", "share"), exist_ok=True)
                live_desktop = os.path.join(live_home, "Desktop", "monitor.desktop")
                shutil.copyfile(monitor_desktop, live_desktop)
                os.chmod(live_desktop, 0o644)
                with open(live_desktop, "rb") as fh:
                    expected_digest = hashlib.sha256(fh.read()).hexdigest()
                live_env = os.environ.copy()
                live_env["HOME"] = live_home
                live_env["GVFS_DISABLE_FUSE"] = "1"
                live_env.pop("GIO_USE_VFS", None)
                live_res = subprocess.run(
                    [
                        dbus_run_bin,
                        "--",
                        "bash",
                        "-c",
                        (
                            f"set -euo pipefail\n{func_src}\n"
                            "trust_default_desktop_files\n"
                            f"gio info -a metadata::xfce-exe-checksum {live_desktop!r}\n"
                        ),
                    ],
                    env=live_env,
                    capture_output=True,
                    text=True,
                )
                self.assertEqual(live_res.returncode, 0, f"stderr={live_res.stderr}")
                self.assertEqual(stat.S_IMODE(os.stat(live_desktop).st_mode), 0o755)
                self.assertIn(f"metadata::xfce-exe-checksum: {expected_digest}", live_res.stdout)

    def _expected_package_version(self):
        with open(os.path.join(REPO_ROOT, "debian", "changelog"), encoding="utf-8") as fh:
            match = re.match(r"safebox \(([^)]+)\)", fh.readline())
        self.assertIsNotNone(match)
        return match.group(1).split("-", 1)[0]

    def test_wave1_cgroup_events_and_clipboard_events(self):
        # 1. Watchdog cgroup v2 event deltas
        counters, events = safebox_gui_state.detect_cgroup_event_deltas(
            {
                "running": True,
                "pids_events_max": 2,
                "memory_events_oom": 1,
                "memory_events_oom_kill": 0,
            },
            {},
        )
        self.assertEqual(
            events,
            [
                ("watchdog_event_pids_max", 2, 2),
                ("watchdog_event_mem_oom", 1, 1),
            ],
        )
        # No duplicate alert when unchanged
        counters2, events2 = safebox_gui_state.detect_cgroup_event_deltas(
            {
                "running": True,
                "pids_events_max": 2,
                "memory_events_oom": 1,
                "memory_events_oom_kill": 1,
            },
            counters,
        )
        self.assertEqual(events2, [("watchdog_event_mem_oom_kill", 1, 1)])
        # Resets when stopped
        idle_counters, idle_events = safebox_gui_state.detect_cgroup_event_deltas(
            {"running": False}, counters2
        )
        self.assertEqual(idle_counters, {})
        self.assertEqual(idle_events, [])

        # 3. Clipboard truncation and ANSI/BiDi sanitization events
        recorded = []
        bridge = safebox_gui_state.TextClipboardBridge(
            mode="guest_to_host",
            guest_display=":21",
            guest_xauthority=None,
            host_display=":0",
            host_xauthority=None,
            tool_name="xsel",
            tool_path="/usr/bin/xsel",
            max_bytes=16,
            on_event=lambda k, p: recorded.append((k, p)),
        )
        written = []
        bridge._write_text = lambda disp, xauth, text: (written.append(text) or True)
        fake_res = subprocess.CompletedProcess(
            args=["xsel"],
            returncode=0,
            stdout=b"hello\x1b[31mworld-extra-bytes-exceeding-limit",
            stderr=b"",
        )
        with unittest.mock.patch.object(
            safebox_gui_state.subprocess, "run", return_value=fake_res
        ):
            self.assertTrue(bridge.sync_once())
        event_keys = [k for k, _ in recorded]
        self.assertIn("watchdog_event_clip_truncated", event_keys)
        self.assertIn("watchdog_event_clip_sanitized", event_keys)
        self.assertEqual(written, ["helloworld-"])

    def test_wave2_guest_init_c_utf8_locale(self):
        # Verify guest-init enforces LANG=C.UTF-8 / LC_ALL=C.UTF-8 / LC_MESSAGES=C.UTF-8
        # when SAFEBOX_LANG=C.UTF-8 (used by --identity-mask) even if host had tr_TR.UTF-8.
        guest_init_path = os.path.join(REPO_ROOT, "usr", "share", "safebox", "guest-init")
        with open(guest_init_path, "r", encoding="utf-8") as fh:
            lines = fh.readlines()
        locale_block = []
        capturing = False
        for line in lines:
            if line.startswith('guest_lang="C.UTF-8"'):
                capturing = True
            if capturing:
                locale_block.append(line)
                if line.startswith("export LC_MESSAGES="):
                    break
        self.assertGreater(len(locale_block), 4, "guest-init locale block not found")
        script = (
            "".join(locale_block)
            + 'printf "LANG=%s|LC_ALL=%s|LC_MESSAGES=%s\\n" "$LANG" "$LC_ALL" "$LC_MESSAGES"\n'
        )
        env = os.environ.copy()
        env["LANG"] = "tr_TR.UTF-8"
        env["LC_ALL"] = "tr_TR.UTF-8"
        env["SAFEBOX_LANG"] = "C.UTF-8"
        res = subprocess.run(
            ["bash", "-c", script],
            env=env,
            capture_output=True,
            text=True,
            check=True,
        )
        self.assertEqual(
            res.stdout.strip(),
            "LANG=C.UTF-8|LC_ALL=C.UTF-8|LC_MESSAGES=C.UTF-8",
        )

    def test_wave3_landlock_abi_enforcement_fallback_and_non_dumpable(self):
        import ctypes
        import errno
        import importlib.util
        import io

        ll_path = os.path.join(REPO_ROOT, "usr", "share", "safebox", "guest_landlock.py")
        spec = importlib.util.spec_from_file_location("guest_landlock", ll_path)
        guest_landlock = importlib.util.module_from_spec(spec)
        spec.loader.exec_module(guest_landlock)

        # 1. ABI struct sizes and bitmask checks (v1-v4, no v5 IOCTL_DEV bit 15)
        self.assertEqual(ctypes.sizeof(guest_landlock.LandlockRulesetAttrV1), 8)
        self.assertEqual(ctypes.sizeof(guest_landlock.LandlockRulesetAttrV4), 16)
        self.assertEqual(guest_landlock.LANDLOCK_PATH_BENEATH_SIZE, 12)
        self.assertEqual(guest_landlock.handled_fs_mask_for_abi(1), 0x1FFF)
        self.assertEqual(guest_landlock.handled_fs_mask_for_abi(2), 0x3FFF)
        self.assertEqual(guest_landlock.handled_fs_mask_for_abi(3), 0x7FFF)
        self.assertEqual(guest_landlock.handled_fs_mask_for_abi(5), 0x7FFF)

        # 2. Graceful fallback when kernel returns ENOSYS
        class FakeLibcNosys:
            def syscall(self, *args):
                ctypes.set_errno(errno.ENOSYS)
                return -1

            def prctl(self, *args):
                return 0

        stderr_buf = io.StringIO()
        with unittest.mock.patch.object(guest_landlock.sys, "stderr", stderr_buf):
            ok, abi, status = guest_landlock.apply_landlock(libc=FakeLibcNosys())
        self.assertFalse(ok)
        self.assertIsNone(abi)
        self.assertEqual(status, "unsupported")
        self.assertIn("[WATCHDOG] Landlock desteklenmiyor, atlandi", stderr_buf.getvalue())

        # 3. Graceful FS skip under experimental_sudo (when block_tcp=False)
        class FakeLibcAbi4:
            def syscall(self, nr, *args):
                if nr.value == guest_landlock.SYS_LANDLOCK_CREATE_RULESET and args[2].value == 1:
                    return 4
                return -1

            def prctl(self, *args):
                return 0

        stderr_sudo = io.StringIO()
        with unittest.mock.patch.object(guest_landlock.sys, "stderr", stderr_sudo):
            ok, abi, status = guest_landlock.apply_landlock(
                experimental_sudo=True, block_tcp=False, libc=FakeLibcAbi4()
            )
        self.assertFalse(ok)
        self.assertEqual(abi, 4)
        self.assertEqual(status, "skipped_sudo")
        self.assertIn("Deneysel sudo", stderr_sudo.getvalue())

        # 4. Real kernel enforcement in isolated subprocess (if kernel supports Landlock)
        live_abi = guest_landlock.detect_landlock_abi()
        if live_abi is not None and live_abi >= 1:
            with tempfile.TemporaryDirectory() as tmp:
                ro_dir = os.path.join(tmp, "ro_dir")
                rw_dir = os.path.join(tmp, "rw_dir")
                os.makedirs(ro_dir)
                os.makedirs(rw_dir)
                with open(os.path.join(ro_dir, "existing.txt"), "w", encoding="utf-8") as fh:
                    fh.write("read-ok")

                probe = (
                    "import os, sys\n"
                    f"ro_dir, rw_dir = {ro_dir!r}, {rw_dir!r}\n"
                    "assert open(os.path.join(ro_dir, 'existing.txt')).read() == 'read-ok'\n"
                    "try:\n"
                    "    open(os.path.join(ro_dir, 'denied.txt'), 'w').write('no')\n"
                    "    sys.exit(2)\n"
                    "except PermissionError:\n"
                    "    pass\n"
                    "open(os.path.join(rw_dir, 'allowed.txt'), 'w').write('yes')\n"
                    "print('LANDLOCK_ENFORCED_OK')\n"
                )
                cmd = [
                    sys.executable,
                    ll_path,
                    "--landlock",
                    "--custom-only",
                    "--ro-path",
                    ro_dir,
                    "--rw-path",
                    rw_dir,
                ]
                for sys_ro in ("/usr", "/lib", "/lib64", "/bin", "/etc", "/proc", "/dev"):
                    if os.path.exists(sys_ro):
                        cmd.extend(["--ro-path", sys_ro])
                cmd.extend(["--", sys.executable, "-c", probe])
                res = subprocess.run(cmd, capture_output=True, text=True, timeout=10)
                self.assertEqual(
                    res.returncode,
                    0,
                    f"stdout={res.stdout} stderr={res.stderr}",
                )
                self.assertIn("LANDLOCK_ENFORCED_OK", res.stdout)
                self.assertIn("Landlock LSM etkinleştirildi", res.stderr)

        # 5. Real PR_SET_DUMPABLE=0 check in isolated subprocess
        # (Note: Linux resets dumpable on execve of readable binaries, so verify in-process after prctl)
        dump_probe = (
            "import ctypes, importlib.util\n"
            f"spec = importlib.util.spec_from_file_location('guest_landlock', {ll_path!r})\n"
            "mod = importlib.util.module_from_spec(spec)\n"
            "spec.loader.exec_module(mod)\n"
            "assert mod.apply_non_dumpable() is True\n"
            "libc = ctypes.CDLL(None, use_errno=True)\n"
            "val = libc.prctl(3, 0, 0, 0, 0)\n"  # PR_GET_DUMPABLE == 3
            "assert val == 0, f'expected dumpable=0, got {val}'\n"
            "print('NON_DUMPABLE_OK')\n"
        )
        res_nd = subprocess.run(
            [sys.executable, "-c", dump_probe],
            capture_output=True,
            text=True,
            timeout=10,
        )
        self.assertEqual(
            res_nd.returncode, 0, f"stdout={res_nd.stdout} stderr={res_nd.stderr}"
        )
        self.assertIn("NON_DUMPABLE_OK", res_nd.stdout)
        self.assertIn("PR_SET_DUMPABLE=0", res_nd.stderr)
        self.assertFalse(hasattr(safebox_gui_state, "calculate_isolation_score"))

    def test_distro_portability_diagnostics_and_adw12_gui_compatibility(self):
        import safebox_diagnostics

        # 1. Verify safebox_gui.py has zero Libadwaita 1.4+ / GTK 4.10+ only widgets
        with open(
            os.path.join(REPO_ROOT, "usr", "share", "safebox", "safebox_gui.py"),
            "r",
            encoding="utf-8",
        ) as fh:
            gui_src = fh.read()
        for forbidden in (
            "Adw.ToolbarView",
            "Adw.NavigationSplitView",
            "Adw.NavigationPage",
            "Adw.Breakpoint",
            "Adw.SpinRow",
            "Adw.SwitchRow",
            "Gtk.FileDialog",
        ):
            self.assertNotIn(forbidden, gui_src, f"Found Libadwaita 1.4+ widget {forbidden}")

        # 2. Verify debian/control allows Libadwaita 1.2+ and debian/install ships guest_landlock.py
        with open(os.path.join(REPO_ROOT, "debian", "control"), "r", encoding="utf-8") as fh:
            control_txt = fh.read()
        self.assertIn("gir1.2-adw-1 (>= 1.2)", control_txt)
        with open(os.path.join(REPO_ROOT, "debian", "install"), "r", encoding="utf-8") as fh:
            install_txt = fh.read()
        self.assertIn("usr/share/safebox/guest_landlock.py", install_txt)

        # 3. Verify distro hints (Ubuntu AppArmor, Debian userns, FUSE, Arch subuid, non-systemd)
        with tempfile.TemporaryDirectory() as tmp:
            with open(os.path.join(tmp, "apparmor_restrict_unprivileged_userns"), "w") as fh:
                fh.write("1\n")
            with open(os.path.join(tmp, "unprivileged_userns_clone"), "w") as fh:
                fh.write("0\n")
            hints = safebox_diagnostics.collect_host_portability_hints(
                language="tr",
                proc_sys_kernel=tmp,
                fuse_dev=os.path.join(tmp, "no_fuse"),
                subuid_path=os.path.join(tmp, "no_subuid"),
                subgid_path=os.path.join(tmp, "no_subgid"),
                which=lambda _name: None,
                username="testuser",
                uid=1000,
            )
            joined = "\n".join(hints)
            self.assertIn("apparmor_restrict_unprivileged_userns=1", joined)
            self.assertIn("unprivileged_userns_clone=0", joined)
            self.assertIn("FUSE", joined)
            self.assertIn("subuid", joined)
            self.assertIn("systemd-run", joined)

    def test_gui_version_comparison_and_update_status(self):
        self.assertEqual(safebox_gui.parse_version_tuple("v2.6.10"), (2, 6, 10))
        self.assertEqual(safebox_gui.parse_version_tuple("2.6.4"), (2, 6, 4))
        self.assertIsNone(safebox_gui.parse_version_tuple("invalid"))
        self.assertEqual(safebox_gui.compare_versions("2.6.4", "2.6.4"), "up_to_date")
        self.assertEqual(safebox_gui.compare_versions("2.6.4", "2.6.10"), "outdated")
        self.assertEqual(safebox_gui.compare_versions("2.6.4", "2.5.9"), "up_to_date")
        self.assertEqual(safebox_gui.compare_versions("v2.6.4", "v2.6.10"), "outdated")
        self.assertEqual(safebox_gui.compare_versions("2.6.4", "bad"), "unknown")

    def test_engine_log_rejects_fifo_without_blocking_and_rejects_symlink(self):
        with tempfile.TemporaryDirectory() as td:
            fifo_path = os.path.join(td, "engine.fifo")
            os.mkfifo(fifo_path)
            lines, err = safebox_gui.read_recent_engine_log(fifo_path)
            self.assertEqual(lines, [])
            self.assertIsNotNone(err)

            secret_path = os.path.join(td, "secret.txt")
            with open(secret_path, "w", encoding="utf-8") as fh:
                fh.write("=== [session] ===\n[ERROR] SECRET_DATA_MUST_NOT_LEAK\n")
            sym_path = os.path.join(td, "engine_symlink.log")
            os.symlink(secret_path, sym_path)
            sym_lines, sym_err = safebox_gui.read_recent_engine_log(sym_path)
            self.assertEqual(sym_lines, [])
            self.assertIsNotNone(sym_err)
            self.assertNotIn("SECRET_DATA_MUST_NOT_LEAK", "\n".join(sym_lines))

    def test_start_stop_launch_id_race_closing_guards_and_107_classification(self):
        # 1. Exit 107 classification keeps systemd-run user bus failure as cgroup error.
        self.assertFalse(
            safebox_gui.is_non_cgroup_exit_107(
                [
                    "[HATA] systemd-run: Failed to connect to bus: No medium found",
                    "[HATA] Güvenlik politikası (Cgroup/systemd-run) uygulanamadığı için başlatma iptal edildi.",
                ]
            )
        )
        self.assertTrue(
            safebox_gui.is_non_cgroup_exit_107(
                ["[HATA] bwrap: setting up uid map: Permission denied"]
            )
        )
        self.assertTrue(
            safebox_gui.is_non_cgroup_exit_107(
                ["[ERROR] System D-Bus could not start."]
            )
        )

        # 2. Stale launch_id and _closing guards must not clobber active session or touch widgets.
        gui = safebox_gui.SafeBoxGUI.__new__(safebox_gui.SafeBoxGUI)
        gui.language = "tr"
        gui._closing = False
        gui._launch_id = 2
        gui._busy_starting = True
        gui._busy_stopping = False
        gui._sandbox_proc = "active-proc-2"
        gui.btn_start = mock.Mock()
        gui.append_log = mock.Mock()
        gui.refresh_status = mock.Mock()

        # Stale finish from launch #1 is ignored while launch #2 is active.
        self.assertFalse(gui.on_sandbox_finished(1, launch_id=1))
        self.assertTrue(gui._busy_starting)
        self.assertEqual(gui._sandbox_proc, "active-proc-2")
        gui.btn_start.set_sensitive.assert_not_called()

        # Stale _finish_stop_sandbox from launch #1 does not clear launch #2 state.
        gui._busy_stopping = True
        gui._finish_stop_sandbox(0, "", "", stop_launch_id=1)
        self.assertFalse(gui._busy_stopping)
        self.assertTrue(gui._busy_starting)
        self.assertEqual(gui._sandbox_proc, "active-proc-2")

        # Per-session captured output isolates error dialog from stale safebox-engine.log.
        dialogs = []
        gui._show_sandbox_error_dialog = lambda rc, lines: dialogs.append((rc, list(lines)))
        gui._active_finish_capture = {
            "lines": ["[HATA] Bilinmeyen seçenek: --bad-flag"],
            "error": None,
        }
        with tempfile.TemporaryDirectory() as fake_home:
            stale_log = os.path.join(
                fake_home, ".local", "share", "safebox", "safebox-engine.log"
            )
            os.makedirs(os.path.dirname(stale_log))
            with open(stale_log, "w", encoding="utf-8") as fh:
                fh.write("=== [old] ===\n[HATA] STALE_OLD_SESSION_ERROR\n")
            with mock.patch.dict(os.environ, {"HOME": fake_home}):
                gui.on_sandbox_finished(108, launch_id=2)
        self.assertEqual(len(dialogs), 1)
        self.assertEqual(dialogs[0][0], 108)
        self.assertIn("Bilinmeyen seçenek", "\n".join(dialogs[0][1]))
        self.assertNotIn("STALE_OLD_SESSION_ERROR", "\n".join(dialogs[0][1]))
        gui._active_finish_capture = None

        # _closing=True suppresses all post-close idle callbacks cleanly.
        gui._closing = True
        dialogs.clear()
        self.assertFalse(gui.on_sandbox_finished(1, launch_id=2))
        self.assertFalse(gui._finish_stop_sandbox(1, "", "err"))
        self.assertFalse(gui._finish_rootfs_install(1))
        self.assertEqual(dialogs, [])

    def test_combo_value_invalid_list_position_and_profile_ux(self):
        from types import SimpleNamespace

        gui = safebox_gui.SafeBoxGUI.__new__(safebox_gui.SafeBoxGUI)
        gui.Gtk = SimpleNamespace(INVALID_LIST_POSITION=4294967295)

        class _Model:
            def __init__(self, items):
                self._items = items

            def get_n_items(self):
                return len(self._items)

            def get_string(self, idx):
                return self._items[idx]

        class _Row:
            def __init__(self, model, selected):
                self._model = model
                self._selected = selected

            def get_model(self):
                return self._model

            def get_selected(self):
                return self._selected

        self.assertIsNone(gui._combo_value(None))
        self.assertIsNone(gui._combo_value(_Row(None, 4294967295)))
        self.assertIsNone(gui._combo_value(_Row(_Model([]), 4294967295)))
        self.assertIsNone(gui._combo_value(_Row(_Model(["800x600"]), 5)))
        self.assertEqual(gui._combo_value(_Row(_Model(["800x600", "1024x768"]), 1)), "1024x768")

        # Verify updated profile navigation text and Flexible/Esnek pids label.
        self.assertIn(
            "İzinler ve Paylaşım",
            safebox_gui_state.translate("tr", "profile_required_body"),
        )
        self.assertIn(
            "Permissions & Sharing",
            safebox_gui_state.translate("en", "profile_required_body"),
        )
        self.assertIn("Esnek", safebox_gui_state.translate("tr", "pids_limit_2048"))
        self.assertIn("Flexible", safebox_gui_state.translate("en", "pids_limit_2048"))

        # Verify clicking an active segmented profile button (reached via toggle match) stays checked.
        class _ToggleBtn:
            def __init__(self, active):
                self._active = active

            def get_active(self):
                return self._active

            def set_active(self, val):
                self._active = bool(val)

        gui._updating_settings = False
        gui.selected_profile = "balanced"
        gui.active_profile_name = "dev"
        dev_btn = _ToggleBtn(False)  # Gtk.ToggleButton flipped True -> False on click
        gui._on_profile_button_toggled(dev_btn, "dev")
        self.assertTrue(dev_btn.get_active())

    def test_update_check_large_json_http_errors_and_noninteractive_git(self):
        import http.client
        import io
        import urllib.error

        # 1. Large (>64 KiB) valid GitHub Release JSON is parsed without truncation.
        padding = "A" * (120 * 1024)
        large_payload = json.dumps({"tag_name": "v2.8.0", "body": padding}).encode("utf-8")

        class _FakeResp:
            status = 200

            def __init__(self, raw):
                self._buf = io.BytesIO(raw)

            def read(self, n=-1):
                return self._buf.read(n)

            def __enter__(self):
                return self

            def __exit__(self, *args):
                return False

        with mock.patch.object(
            safebox_gui.urllib.request, "urlopen", return_value=_FakeResp(large_payload)
        ):
            ver, err_kind = safebox_gui.fetch_latest_release_info(repo_dir="/nonexistent")
        self.assertEqual((ver, err_kind), ("2.8.0", None))

        # 2. HTTP 403 rate-limit and HTTPException yield 'check_failed', while URLError yields 'offline'.
        http_403 = urllib.error.HTTPError(
            safebox_gui._GITHUB_RELEASES_API_URL, 403, "rate limit", {}, None
        )
        with mock.patch.object(
            safebox_gui.urllib.request, "urlopen", side_effect=http_403
        ):
            self.assertEqual(
                safebox_gui.fetch_latest_release_info(repo_dir="/nonexistent"),
                (None, "check_failed"),
            )

        with mock.patch.object(
            safebox_gui.urllib.request,
            "urlopen",
            side_effect=http.client.BadStatusLine("bad"),
        ):
            self.assertEqual(
                safebox_gui.fetch_latest_release_info(repo_dir="/nonexistent"),
                (None, "check_failed"),
            )

        with mock.patch.object(
            safebox_gui.urllib.request,
            "urlopen",
            side_effect=urllib.error.URLError("network unreachable"),
        ):
            self.assertEqual(
                safebox_gui.fetch_latest_release_info(repo_dir="/nonexistent"),
                (None, "offline"),
            )

        # 3. git ls-remote fallback enforces non-interactive env and stdin=DEVNULL.
        with tempfile.TemporaryDirectory() as fake_repo:
            os.makedirs(os.path.join(fake_repo, ".git"))
            git_out = subprocess.CompletedProcess(
                args=["git"],
                returncode=0,
                stdout="deadbeef\trefs/tags/v2.7.5\n",
                stderr="",
            )
            with mock.patch.object(
                safebox_gui.urllib.request, "urlopen", side_effect=http_403
            ):
                with mock.patch.object(
                    safebox_gui.subprocess, "run", return_value=git_out
                ) as run_mock:
                    ver_git, err_git = safebox_gui.fetch_latest_release_info(
                        repo_dir=fake_repo
                    )
            self.assertEqual((ver_git, err_git), ("2.7.5", None))
            call_kwargs = run_mock.call_args.kwargs
            self.assertIs(call_kwargs["stdin"], subprocess.DEVNULL)
            self.assertEqual(call_kwargs["env"]["GIT_TERMINAL_PROMPT"], "0")
            self.assertIn("BatchMode=yes", call_kwargs["env"]["GIT_SSH_COMMAND"])

        # 4. Sidebar footer distinguishes 'check_failed' vs 'offline'.
        class _Footer:
            text = ""
            tooltip = None

            def set_text(self, val):
                self.text = val

            def set_tooltip_text(self, val):
                self.tooltip = val

        gui = safebox_gui.SafeBoxGUI.__new__(safebox_gui.SafeBoxGUI)
        gui.version = "2.7.0"
        gui.language = "tr"
        gui._closing = False
        gui.sidebar_footer = _Footer()
        gui._apply_update_check_result(None, "check_failed")
        self.assertEqual(gui._update_status, "check_failed")
        self.assertIn("Kontrol edilemedi", gui.sidebar_footer.text)
        gui._apply_update_check_result(None, "offline")
        self.assertEqual(gui._update_status, "offline")
        self.assertIn("Çevrimdışı", gui.sidebar_footer.text)

    def test_diagnostics_ram_mb_1536_and_corrupt_rootfs_detection(self):
        import safebox_diagnostics

        with tempfile.TemporaryDirectory() as td:
            # 1. Corrupt RootFS directory with usr/ but status_data["rootfs_ok"] == False must warn, not OK.
            corrupt_rf = os.path.join(td, "corrupt_rootfs")
            os.makedirs(os.path.join(corrupt_rf, "usr"))
            lines, _ok, warn_cnt, _err, _fix = safebox_gui.collect_health_diagnostics(
                gui_version=safebox_gui_state.get_app_version(),
                language="tr",
                status_data={"rootfs_ok": False, "rootfs_path": corrupt_rf},
                settings_path=os.path.join(td, "no_settings.json"),
                engine_log_path=os.path.join(td, "no_engine.log"),
            )
            joined_health = "\n".join(msg for msg, _ in lines)
            self.assertGreaterEqual(warn_cnt, 1)
            self.assertNotIn(f"[OK] RootFS dizini mevcut: {corrupt_rf}", joined_health)
            self.assertIn("eksik veya bozuk", joined_health)

            # 2. test ultra with 1536 MB RAM matches memory.max == 1536 * 1024 * 1024 (1610612736).
            fake_proc = os.path.join(td, "proc")
            fake_cg = os.path.join(td, "cgroup")
            pid = "99999"
            os.makedirs(os.path.join(fake_proc, pid))
            scope_rel = "user.slice/safebox-app.scope"
            os.makedirs(os.path.join(fake_cg, scope_rel))
            with open(os.path.join(fake_proc, pid, "cgroup"), "w", encoding="utf-8") as fh:
                fh.write(f"0::/{scope_rel}\n")
            with open(
                os.path.join(fake_cg, scope_rel, "memory.max"), "w", encoding="utf-8"
            ) as fh:
                fh.write(str(1536 * 1024 * 1024) + "\n")
            with open(
                os.path.join(fake_cg, scope_rel, "cpu.max"), "w", encoding="utf-8"
            ) as fh:
                fh.write("200000 100000\n")

            diag_logs = []
            safebox_diagnostics.run_diagnostics(
                is_ultra=True,
                expected_ram_gb=2,
                expected_ram_mb=1536,
                expected_cpu_cores=2,
                net_shared=False,
                seccomp_enabled=True,
                sandbox_mode="host",
                language="tr",
                query_status_fn=lambda: {
                    "running": True,
                    "mode": "host",
                    "ram_gb": 2,
                    "ram_mb": 1536,
                    "cpu_cores": 2,
                    "host_mode_ok": True,
                    "host_mode_missing": [],
                },
                find_pid_fn=lambda retries=1, status_out=None: (
                    status_out.update(
                        {
                            "running": True,
                            "mode": "host",
                            "ram_gb": 2,
                            "ram_mb": 1536,
                            "cpu_cores": 2,
                        }
                    )
                    or pid
                ),
                log_fn=diag_logs.append,
                on_complete_fn=lambda: None,
                cpu_count_fn=lambda: 4,
                cgroup_root=fake_cg,
                proc_root=fake_proc,
            )
            joined_ultra = "\n".join(diag_logs)
            self.assertIn("Cgroup RAM: Seçilen değer uygulandı (memory.max=1610612736)", joined_ultra)
            self.assertNotIn("Cgroup RAM: HATALI!", joined_ultra)

    def test_running_status_clears_busy_starting_updates_hero_card_and_workspace_desktop(self):
        class _LabelStub:
            def __init__(self):
                self.text = ""
                self.classes = set()

            def set_text(self, val):
                self.text = val

            def add_css_class(self, cls):
                self.classes.add(cls)

            def remove_css_class(self, cls):
                self.classes.discard(cls)

        class _BtnStub(_LabelStub):
            def __init__(self):
                super().__init__()
                self.label = ""
                self.sensitive = True
                self.visible = True

            def set_label(self, val):
                self.label = val

            def set_sensitive(self, val):
                self.sensitive = bool(val)

            def set_visible(self, val):
                self.visible = bool(val)

        class _ComboStub:
            def __init__(self, idx):
                self._idx = idx

            def get_selected(self):
                return self._idx

        gui = safebox_gui.SafeBoxGUI.__new__(safebox_gui.SafeBoxGUI)
        gui.version = "2.7.1"
        gui.language = "tr"
        gui._busy_starting = True
        gui._busy_importing = True
        gui._busy_installing = False
        gui._busy_stopping = False
        gui._watchdog_unresponsive = False
        gui._watchdog_reason_key = None
        gui._status_diagnostic = None
        gui._last_status_diagnostic = None
        gui._last_status_diagnostic_language = "tr"
        gui.status_badge = _LabelStub()
        gui.status_dot = _LabelStub()
        gui.overview_status_title = _LabelStub()
        gui.overview_footer = _LabelStub()
        gui.rootfs_badge = _LabelStub()
        gui.btn_install_rootfs = _BtnStub()
        gui.btn_start = _BtnStub()
        gui.btn_import_file = _BtnStub()
        gui.sandbox_mode_combo = _ComboStub(1)

        # 1. Before engine reports running=True, hero card shows "Sanal alan başlatılıyor…"
        gui._status_data = {"running": False, "rootfs_ok": True, "host_mode_ok": True}
        gui._update_status_labels()
        self.assertTrue(gui._busy_starting)
        self.assertEqual(gui.overview_status_title.text, "Sanal alan başlatılıyor…")
        self.assertIn("başlatılıyor", gui.overview_footer.text)

        # 2. Once engine reports running=True, _busy_starting & _busy_importing clear and hero updates
        gui._status_data = {
            "running": True,
            "rootfs_ok": True,
            "host_mode_ok": True,
            "display": ":10",
            "child_pid": 4321,
            "resolution": "1366x768",
            "ram_mb": 4096,
        }
        gui._update_status_labels()
        self.assertFalse(gui._busy_starting)
        self.assertFalse(gui._busy_importing)
        self.assertEqual(gui.status_badge.text, "Çalışıyor")
        self.assertEqual(gui.overview_status_title.text, "Sanal alan çalışıyor")
        self.assertEqual(gui.btn_start.label, "Durdur")
        self.assertIn("Sanal alan çalışıyor", gui.overview_footer.text)
        self.assertIn(":10", gui.overview_footer.text)
        self.assertNotIn("SafeBox v2.7.1 hazır", gui.overview_footer.text)

        # 3. English localization also shows "Sandbox is running" and active footer
        gui.language = "en"
        gui._update_status_labels()
        self.assertEqual(gui.status_badge.text, "Running")
        self.assertEqual(gui.overview_status_title.text, "Sandbox is running")
        self.assertIn("Sandbox is running", gui.overview_footer.text)
        self.assertIn("Display :10", gui.overview_footer.text)

        # 4. When session stops, footer returns to ready summary
        gui._status_data = {"running": False, "rootfs_ok": True, "host_mode_ok": True}
        gui.language = "tr"
        gui._update_status_labels()
        self.assertEqual(gui.overview_status_title.text, "Oturum başlatılmaya hazır")
        self.assertIn("SafeBox v2.7.1 hazır", gui.overview_footer.text)

        # 5. MemAvailable-aware RAM headroom warning & tmpfs 50% note
        eight_gib = 8 * 1024 * 1024 * 1024
        four_gib_avail = 4 * 1024 * 1024 * 1024
        self.assertEqual(
            safebox_gui_state.ram_mb_exceeds_safe_headroom(
                3800, memory_bytes=eight_gib, available_bytes=four_gib_avail
            ),
            8192,
        )
        self.assertIsNone(
            safebox_gui_state.ram_mb_exceeds_safe_headroom(
                2048, memory_bytes=eight_gib, available_bytes=four_gib_avail
            )
        )
        self.assertIn(
            "tmpfs",
            safebox_gui_state.translate("tr", "memory_mb_description", total=7303, tmpfs_gib="3.6"),
        )

        # 6. Verify safebox-workspace.desktop branding and packaging entries
        ws_desktop = os.path.join(
            REPO_ROOT, "usr", "share", "applications", "safebox-workspace.desktop"
        )
        self.assertTrue(os.path.isfile(ws_desktop))
        with open(ws_desktop, "r", encoding="utf-8") as fh:
            ws_content = fh.read()
        self.assertIn("NoDisplay=true", ws_content)
        self.assertIn("StartupWMClass=SafeBoxWorkspace", ws_content)
        self.assertIn("Icon=safebox", ws_content)
        self.assertIn("Name[tr]=SafeBox Güvenli Çalışma Alanı", ws_content)

        with open(os.path.join(REPO_ROOT, "debian", "install"), "r", encoding="utf-8") as fh:
            self.assertIn("safebox-workspace.desktop", fh.read())
        with open(
            os.path.join(REPO_ROOT, "packaging", "arch", "PKGBUILD"), "r", encoding="utf-8"
        ) as fh:
            self.assertIn("safebox-workspace.desktop", fh.read())

    def test_update_status_css_install_detection_deb_target_and_sha256_verification(self):
        import hashlib

        # 1. _detect_install_method(): snap / git / deb / other
        self.assertEqual(
            safebox_gui._detect_install_method(
                app_file="/usr/share/safebox/safebox_gui.py",
                environ={"SNAP": "/snap/safebox/current"},
            ),
            ("snap", "/snap/safebox/current"),
        )
        with tempfile.TemporaryDirectory() as td:
            git_repo = os.path.join(td, "repo")
            os.makedirs(os.path.join(git_repo, ".git"))
            nested_py = os.path.join(git_repo, "usr", "share", "safebox", "safebox_gui.py")
            os.makedirs(os.path.dirname(nested_py))
            with open(nested_py, "w", encoding="utf-8") as fh:
                fh.write("# stub\n")
            self.assertEqual(
                safebox_gui._detect_install_method(app_file=nested_py, environ={}),
                ("git", os.path.realpath(git_repo)),
            )

            other_py = os.path.join(td, "opt", "safebox", "safebox_gui.py")
            os.makedirs(os.path.dirname(other_py))
            with open(other_py, "w", encoding="utf-8") as fh:
                fh.write("# stub\n")
            self.assertEqual(
                safebox_gui._detect_install_method(app_file=other_py, environ={})[0],
                "other",
            )

        dpkg_ok = subprocess.CompletedProcess(
            args=["dpkg", "-s", "safebox"],
            returncode=0,
            stdout="Package: safebox\nStatus: install ok installed\n",
            stderr="",
        )
        dpkg_fail = subprocess.CompletedProcess(
            args=["dpkg", "-s", "safebox"],
            returncode=1,
            stdout="",
            stderr="not installed",
        )
        with mock.patch("os.path.realpath", return_value="/usr/share/safebox/safebox_gui.py"):
            self.assertEqual(
                safebox_gui._detect_install_method(
                    app_file="/usr/share/safebox/safebox_gui.py",
                    environ={},
                    run_fn=lambda *a, **kw: dpkg_ok,
                ),
                ("deb", "/usr/share/safebox"),
            )
            self.assertEqual(
                safebox_gui._detect_install_method(
                    app_file="/usr/share/safebox/safebox_gui.py",
                    environ={},
                    run_fn=lambda *a, **kw: dpkg_fail,
                )[0],
                "other",
            )

        # 2. .deb distro target matching (pardus23, pardus25, debian12, debian13, ubuntu24.04)
        with tempfile.TemporaryDirectory() as td:
            cases = [
                ("ID=pardus\nVERSION_ID=\"23.2\"\n", "x86_64", "pardus23"),
                ("ID=debian\nVERSION_ID=\"12\"\n", "x86_64", "debian12"),
                ("ID=debian\nVERSION_ID=\"13\"\n", "x86_64", "debian13"),
                ("ID=pardus\nVERSION_ID=\"25.0\"\n", "x86_64", "pardus25"),
                ("ID=ubuntu\nVERSION_ID=\"24.04\"\n", "x86_64", "ubuntu24.04"),
                ("ID=ubuntu\nVERSION_ID=\"22.04\"\n", "x86_64", None),
                ("ID=arch\n", "x86_64", None),
                ("ID=debian\nVERSION_ID=\"12\"\n", "aarch64", None),
            ]
            for idx, (content, arch, expected_target) in enumerate(cases):
                os_rel = os.path.join(td, f"os-release-{idx}")
                with open(os_rel, "w", encoding="utf-8") as fh:
                    fh.write(content)
                self.assertEqual(
                    safebox_gui.match_deb_distro_target(
                        os_release_path=os_rel, arch=arch
                    ),
                    expected_target,
                )

        # 3. URL prefix validation & SHA256SUMS.txt digest verification (match / mismatch / missing)
        self.assertTrue(
            safebox_gui.is_trusted_github_release_asset_url(
                "https://github.com/winexee/safebox/releases/download/v2.7.3/safebox_2.7.3-1_debian12_amd64.deb"
            )
        )
        self.assertFalse(
            safebox_gui.is_trusted_github_release_asset_url(
                "http://github.com/winexee/safebox/releases/download/v2.7.3/SHA256SUMS.txt"
            )
        )
        self.assertFalse(
            safebox_gui.is_trusted_github_release_asset_url(
                "https://evil.example.com/winexee/safebox/releases/download/v2.7.3/SHA256SUMS.txt"
            )
        )

        with tempfile.TemporaryDirectory() as td:
            deb_file = os.path.join(td, "safebox_2.7.3-1_pardus23_amd64.deb")
            payload_bytes = b"fake-deb-binary-payload-for-sha256-test"
            with open(deb_file, "wb") as fh:
                fh.write(payload_bytes)
            real_sha = hashlib.sha256(payload_bytes).hexdigest()
            wrong_sha = "0" * 64
            sums_txt = (
                f"{real_sha}  safebox_2.7.3-1_pardus23_amd64.deb\n"
                f"{'a' * 64}  safebox_2.7.3-1_debian13_amd64.deb\n"
            )
            parsed = safebox_gui.parse_sha256sums_for_asset(
                sums_txt, "safebox_2.7.3-1_pardus23_amd64.deb"
            )
            self.assertEqual(parsed, real_sha)
            self.assertIsNone(
                safebox_gui.parse_sha256sums_for_asset(
                    sums_txt, "safebox_2.7.3-1_ubuntu24.04_amd64.deb"
                )
            )
            self.assertTrue(safebox_gui.verify_file_sha256(deb_file, parsed))
            self.assertFalse(safebox_gui.verify_file_sha256(deb_file, wrong_sha))

            # Reject untrusted URL inside _execute_verified_deb_update before touching pkexec/downloads
            gui_u = safebox_gui.SafeBoxGUI.__new__(safebox_gui.SafeBoxGUI)
            with mock.patch.object(
                safebox_gui,
                "fetch_latest_release_manifest",
                return_value=(
                    "2.7.3",
                    {
                        "safebox_2.7.3-1_pardus23_amd64.deb": "https://attacker.invalid/safebox.deb",
                        "SHA256SUMS.txt": "https://github.com/winexee/safebox/releases/download/v2.7.3/SHA256SUMS.txt",
                    },
                    None,
                ),
            ):
                ok_url, msg_url = gui_u._execute_verified_deb_update(
                    "pardus23", "2.7.3", "tr"
                )
            self.assertFalse(ok_url)
            self.assertIn("reddedildi", msg_url)

        # 4. Sidebar footer & About status CSS classes (.sb-update-current / .sb-update-outdated) and Update button visibility
        class _CssLabel:
            def __init__(self):
                self.text = ""
                self.tooltip = None
                self.classes = set()

            def set_text(self, val):
                self.text = val

            def set_tooltip_text(self, val):
                self.tooltip = val

            def add_css_class(self, cls):
                self.classes.add(cls)

            def remove_css_class(self, cls):
                self.classes.discard(cls)

        class _ActionRowStub:
            def __init__(self):
                self.subtitle = ""

            def set_subtitle(self, val):
                self.subtitle = val

        class _ActionBtnStub:
            def __init__(self):
                self.visible = False
                self.sensitive = True
                self.label = ""

            def set_visible(self, val):
                self.visible = bool(val)

            def set_sensitive(self, val):
                self.sensitive = bool(val)

            def set_label(self, val):
                self.label = val

        gui = safebox_gui.SafeBoxGUI.__new__(safebox_gui.SafeBoxGUI)
        gui.version = "2.7.2"
        gui.language = "tr"
        gui._closing = False
        gui._update_check_in_progress = False
        gui._update_install_in_progress = False
        gui.sidebar_footer_box = _CssLabel()
        gui.sidebar_footer = _CssLabel()
        gui.sidebar_footer_status = _CssLabel()
        gui.about_version_row = _ActionRowStub()
        gui.btn_update_status_badge = _CssLabel()
        gui.btn_check_updates = _ActionBtnStub()
        gui.btn_apply_update = _ActionBtnStub()

        # Up to date -> .sb-update-current, Update button hidden
        gui._apply_update_check_result("2.7.2", None)
        self.assertEqual(gui.sidebar_footer.text, "v2.7.2 · ")
        self.assertEqual(gui.sidebar_footer_status.text, "Güncel")
        self.assertIn("sb-update-current", gui.sidebar_footer_status.classes)
        self.assertNotIn("sb-update-outdated", gui.sidebar_footer_status.classes)
        self.assertIn("sb-update-current", gui.btn_update_status_badge.classes)
        self.assertFalse(gui.btn_apply_update.visible)
        self.assertIn("2.7.2 · Güncel", gui.about_version_row.subtitle)

        # Outdated -> .sb-update-outdated, Update button visible
        gui._apply_update_check_result("2.7.3", None)
        self.assertEqual(gui.sidebar_footer_status.text, "Güncel değil")
        self.assertIn("sb-update-outdated", gui.sidebar_footer_status.classes)
        self.assertNotIn("sb-update-current", gui.sidebar_footer_status.classes)
        self.assertIn("sb-update-outdated", gui.btn_update_status_badge.classes)
        self.assertTrue(gui.btn_apply_update.visible)
        self.assertIn("En son: 2.7.3", gui.about_version_row.subtitle)

        # Offline -> neither green nor red class, Update button hidden
        gui._apply_update_check_result(None, "offline")
        self.assertEqual(gui.sidebar_footer_status.text, "Çevrimdışı")
        self.assertEqual(gui.sidebar_footer_status.classes, set())
        self.assertEqual(gui.btn_update_status_badge.classes, set())
        self.assertFalse(gui.btn_apply_update.visible)


class TestAdvancedFileTransferAndReport(unittest.TestCase):
    def test_transfer_queue_stages_multiple_files_readonly_with_sha256_and_cleanup(self):
        with tempfile.TemporaryDirectory() as tmp:
            src_a = os.path.join(tmp, "alpha.txt")
            src_b = os.path.join(tmp, "beta.json")
            with open(src_a, "wb") as f:
                f.write(b"hello safebox alpha")
            with open(src_b, "wb") as f:
                f.write(b'{"ok": true}')

            staging_root = os.path.join(tmp, "staging")
            queue = safebox_gui_state.ImportTransferQueue(
                staging_root=staging_root, chunk_bytes=4096
            )
            try:
                added = queue.enqueue_paths([src_a, src_b])
                self.assertEqual(len(added), 2)
                queue.wait_idle(timeout=5.0)
                snap = queue.snapshot()
                self.assertEqual(len(snap), 2)
                self.assertTrue(all(it["status"] == "completed" for it in snap))
                self.assertTrue(all(it["progress"] == 1.0 for it in snap))

                import hashlib

                self.assertEqual(
                    snap[0]["sha256"], hashlib.sha256(b"hello safebox alpha").hexdigest()
                )
                self.assertEqual(
                    snap[1]["sha256"], hashlib.sha256(b'{"ok": true}').hexdigest()
                )
                staged_paths = queue.ready_staged_paths()
                self.assertEqual(len(staged_paths), 2)
                for sp in staged_paths:
                    self.assertEqual(os.lstat(sp).st_mode & 0o777, 0o400)
                self.assertEqual(os.lstat(staging_root).st_mode & 0o777, 0o700)

                queue.clear()
                for sp in staged_paths:
                    self.assertFalse(os.path.exists(sp))
            finally:
                queue.close()
                self.assertFalse(os.path.exists(staging_root))

    def test_transfer_queue_rejects_dir_symlink_hardlink_fifo_oversize_and_duplicates(self):
        with tempfile.TemporaryDirectory() as tmp:
            sub_dir = os.path.join(tmp, "folder")
            os.mkdir(sub_dir)
            real_file = os.path.join(tmp, "real.txt")
            with open(real_file, "wb") as f:
                f.write(b"regular content")
            sym_file = os.path.join(tmp, "link.txt")
            os.symlink(real_file, sym_file)
            hl_orig = os.path.join(tmp, "hl_a.txt")
            hl_link = os.path.join(tmp, "hl_b.txt")
            with open(hl_orig, "wb") as f:
                f.write(b"hardlinked")
            os.link(hl_orig, hl_link)
            fifo_path = os.path.join(tmp, "pipe.fifo")
            os.mkfifo(fifo_path)
            big_file = os.path.join(tmp, "big.bin")
            with open(big_file, "wb") as f:
                f.write(b"0123456789ABCDEF")
            missing_file = os.path.join(tmp, "does_not_exist.txt")

            queue = safebox_gui_state.ImportTransferQueue(
                staging_root=os.path.join(tmp, "staging"), max_bytes=15
            )
            try:
                queue.enqueue_paths(
                    [
                        real_file,
                        real_file,
                        sub_dir,
                        sym_file,
                        hl_link,
                        fifo_path,
                        big_file,
                        missing_file,
                    ]
                )
                queue.wait_idle(timeout=5.0)
                snap = queue.snapshot()
                by_src = {}
                for it in snap:
                    by_src.setdefault(it["source_path"], []).append(it)

                self.assertEqual(by_src[real_file][0]["status"], "completed")
                self.assertEqual(by_src[real_file][1]["status"], "rejected")
                self.assertEqual(by_src[real_file][1]["error_key"], "import_err_duplicate")
                self.assertEqual(by_src[sub_dir][0]["status"], "rejected")
                self.assertEqual(by_src[sub_dir][0]["error_key"], "import_err_directory")
                self.assertEqual(by_src[sym_file][0]["status"], "rejected")
                self.assertEqual(by_src[sym_file][0]["error_key"], "import_err_symlink")
                self.assertEqual(by_src[hl_link][0]["status"], "rejected")
                self.assertEqual(by_src[hl_link][0]["error_key"], "import_err_hardlink")
                self.assertEqual(by_src[fifo_path][0]["status"], "rejected")
                self.assertEqual(by_src[fifo_path][0]["error_key"], "import_err_special")
                self.assertEqual(by_src[big_file][0]["status"], "rejected")
                self.assertEqual(by_src[big_file][0]["error_key"], "import_err_too_large")
                self.assertEqual(by_src[missing_file][0]["status"], "rejected")
                self.assertEqual(by_src[missing_file][0]["error_key"], "import_err_missing")

                # Backward-compatible validate_import_file_candidate must also reject hardlinks.
                ok, err_key, _ = safebox_gui_state.validate_import_file_candidate(hl_link)
                self.assertFalse(ok)
                self.assertEqual(err_key, "import_file_invalid_error")
            finally:
                queue.close()

    def test_transfer_queue_cancel_cleans_partial_temp_files(self):
        with tempfile.TemporaryDirectory() as tmp:
            staging_root = os.path.join(tmp, "staging")
            src = os.path.join(tmp, "large.bin")
            with open(src, "wb") as f:
                f.write(b"x" * (512 * 1024))
            queue = safebox_gui_state.ImportTransferQueue(
                staging_root=staging_root, chunk_bytes=4096
            )
            try:
                ids = queue.enqueue_paths([src])
                queue.cancel_item(ids[0])
                queue.wait_idle(timeout=5.0)
                if os.path.isdir(staging_root):
                    for root, _dirs, files in os.walk(staging_root):
                        for fn in files:
                            self.assertFalse(fn.endswith(".tmp"), f"Leftover tmp: {root}/{fn}")
            finally:
                queue.close()

    def test_cli_import_arg_parser_and_open_with_desktop_packaging(self):
        parsed = safebox_gui_state.parse_gui_import_args(
            [
                "--import",
                "/tmp/a.txt",
                "file:///tmp/my%20doc.pdf",
                "https://example.com/evil.exe",
                "/tmp/bad\x00name",
            ]
        )
        self.assertEqual(parsed, ["/tmp/a.txt", "/tmp/my doc.pdf"])
        self.assertEqual(
            safebox_gui_state.parse_gui_import_args(["--import=/tmp/one.txt"]),
            ["/tmp/one.txt"],
        )

        desktop_path = os.path.join(
            REPO_ROOT, "usr", "share", "applications", "safebox-open.desktop"
        )
        with open(desktop_path, encoding="utf-8") as fh:
            desktop_text = fh.read()
        self.assertIn("Exec=safebox --import %F", desktop_text)
        self.assertIn("Name[tr]=SafeBox ile Aç", desktop_text)
        self.assertIn("NoDisplay=true", desktop_text)

        with open(os.path.join(REPO_ROOT, "debian", "install"), encoding="utf-8") as fh:
            self.assertIn("usr/share/applications/safebox-open.desktop", fh.read())
        with open(
            os.path.join(REPO_ROOT, "packaging", "arch", "PKGBUILD"), encoding="utf-8"
        ) as fh:
            self.assertIn("safebox-open.desktop", fh.read())

    def test_session_security_report_privacy_json_and_pdf_export(self):
        # Optional and OFF by default
        self.assertFalse(safebox_gui_state.default_user_settings()["session_report_enabled"])

        q_exp, q_rej = safebox_gui_state.parse_quarantine_summary_counts(
            [
                "[BİLGİ] Karantina aktarımı tamamlandı: 3 dosya (4096 B, 0600/non-exec) -> /home/secretuser/SafeBox-Karantina/2026",
                "[WATCHDOG] Karantina aktarımında 2 öğe reddedildi (symlink=1, hardlink=1).",
            ]
        )
        self.assertEqual((q_exp, q_rej), (3, 2))

        tracker = safebox_gui_state.SessionSecurityReportTracker(
            safebox_version="2.7.3",
            security_profile="strict",
            sandbox_mode="rootfs",
            configured_ram_mb=2048,
            configured_cpu_cores=2,
            mechanisms={
                "seccomp": True,
                "strict_seccomp": True,
                "landlock": True,
                "non_dumpable": True,
                "disable_swap": True,
                "identity_mask": True,
                "quarantine_export": True,
                "pids_max": 512,
            },
            open_permissions={
                "network": False,
                "audio": False,
                "shared_folder": False,
                "clipboard_mode": "off",
                "experimental_writable_rootfs": False,
                "experimental_sudo": False,
            },
            imported_count=2,
            import_rejected_count=1,
        )
        tracker.record_telemetry_sample(
            {
                "running": True,
                "cgroup_ok": True,
                "no_new_privs": "1",
                "seccomp_mode": "2",
                "memory_usage_bytes": 256 * 1024 * 1024,
            },
            cpu_percent=12.5,
        )
        tracker.record_telemetry_sample(
            {
                "running": True,
                "cgroup_ok": True,
                "no_new_privs": "1",
                "seccomp_mode": "2",
                "memory_usage_bytes": 512 * 1024 * 1024,
            },
            cpu_percent=37.5,
        )
        tracker.record_watchdog_alert("pids_max", count=2)
        tracker.record_watchdog_alert("untrusted_path_/home/secretuser/file.txt")  # ignored!

        report = tracker.finalize(
            shutdown_status="normal",
            exit_code=0,
            quarantine_exported_count=q_exp,
            quarantine_rejected_count=q_rej,
        )
        self.assertEqual(report["security_profile"], "strict")
        self.assertEqual(report["resource_summary"]["cpu_avg_percent"], 25.0)
        self.assertEqual(report["resource_summary"]["cpu_peak_percent"], 37.5)
        self.assertEqual(report["resource_summary"]["memory_avg_mib"], 384.0)
        self.assertEqual(report["resource_summary"]["memory_peak_mib"], 512.0)
        self.assertEqual(report["file_transfer_summary"]["imported_count"], 2)
        self.assertEqual(report["file_transfer_summary"]["import_rejected_count"], 1)
        self.assertEqual(report["file_transfer_summary"]["quarantine_exported_count"], 3)
        self.assertEqual(report["file_transfer_summary"]["quarantine_rejected_count"], 2)
        self.assertEqual(report["watchdog_alerts"]["total_count"], 2)
        self.assertEqual(report["watchdog_alerts"]["by_type"], {"pids_max": 2})
        self.assertEqual(report["session"]["shutdown_status"], "normal")
        self.assertTrue(len(report["security_checks"]) >= 8)

        serialized = json.dumps(report, ensure_ascii=False)
        self.assertNotIn("/home/", serialized)
        self.assertNotIn("secretuser", serialized)
        self.assertNotIn("SafeBox-Karantina", serialized)

        with tempfile.TemporaryDirectory() as tmp:
            json_path = os.path.join(tmp, "report.json")
            ok_j, err_j = safebox_gui_state.export_session_report_json(report, json_path)
            self.assertTrue(ok_j, err_j)
            self.assertEqual(os.lstat(json_path).st_mode & 0o777, 0o600)
            with open(json_path, encoding="utf-8") as fh:
                loaded = json.load(fh)
            self.assertEqual(loaded["security_profile"], "strict")

            pdf_path = os.path.join(tmp, "report.pdf")
            ok_p, err_p = safebox_gui_state.export_session_report_pdf(
                report, pdf_path, language="tr"
            )
            self.assertTrue(ok_p, err_p)
            self.assertEqual(os.lstat(pdf_path).st_mode & 0o777, 0o600)
            with open(pdf_path, "rb") as fh:
                header = fh.read(5)
            self.assertEqual(header, b"%PDF-")


class TestSupplyChainSignatureVerification(unittest.TestCase):
    _TEST_PUBKEY = "RWQf6LRCGA9i53mlYecO4IzT51TGPpvWucNSCh1CBM0QTaLn73Y7GFO3"

    def test_default_pubkey_is_empty_and_readiness_is_honest(self):
        self.assertEqual(safebox_gui.SAFEBOX_RELEASE_PUBKEY, "")
        status, key, ms = safebox_gui.get_signature_verification_readiness()
        self.assertEqual(status, "pubkey_unconfigured")
        self.assertIsNone(key)
        self.assertIsNone(ms)

        status_missing, key2, ms2 = safebox_gui.get_signature_verification_readiness(
            pubkey=self._TEST_PUBKEY, which=lambda _name: None
        )
        self.assertEqual(status_missing, "minisign_missing")
        self.assertEqual(key2, self._TEST_PUBKEY)
        self.assertIsNone(ms2)

        status_ready, key3, ms3 = safebox_gui.get_signature_verification_readiness(
            pubkey=self._TEST_PUBKEY, which=lambda _name: "/usr/bin/minisign"
        )
        self.assertEqual(status_ready, "ready")
        self.assertEqual(key3, self._TEST_PUBKEY)
        self.assertEqual(ms3, "/usr/bin/minisign")

    def test_verify_minisign_signature_success_and_fail_closed_cases(self):
        with tempfile.TemporaryDirectory() as tmp:
            sums_file = os.path.join(tmp, "SHA256SUMS.txt")
            sig_file = os.path.join(tmp, "SHA256SUMS.txt.minisig")
            sym_sig = os.path.join(tmp, "sym.minisig")
            with open(sums_file, "wb") as f:
                f.write(b"a" * 64 + b"  safebox_2.7.3-1_debian12_amd64.deb\n")
            with open(sig_file, "wb") as f:
                f.write(b"untrusted comment: test\nRWtestsignature\n")
            os.symlink(sig_file, sym_sig)

            # 1. Unconfigured key -> fail-closed
            ok, code, _ = safebox_gui.verify_minisign_signature(
                sums_file, sig_file, pubkey="", which=lambda _n: "/usr/bin/minisign"
            )
            self.assertFalse(ok)
            self.assertEqual(code, "pubkey_unconfigured")

            # 2. Missing minisign binary -> fail-closed
            ok, code, _ = safebox_gui.verify_minisign_signature(
                sums_file, sig_file, pubkey=self._TEST_PUBKEY, which=lambda _n: None
            )
            self.assertFalse(ok)
            self.assertEqual(code, "minisign_missing")

            # 3. Missing signature file or symlink -> fail-closed
            ok, code, _ = safebox_gui.verify_minisign_signature(
                sums_file,
                os.path.join(tmp, "missing.minisig"),
                pubkey=self._TEST_PUBKEY,
                which=lambda _n: "/usr/bin/minisign",
            )
            self.assertFalse(ok)
            self.assertEqual(code, "sig_missing")

            ok, code, _ = safebox_gui.verify_minisign_signature(
                sums_file,
                sym_sig,
                pubkey=self._TEST_PUBKEY,
                which=lambda _n: "/usr/bin/minisign",
            )
            self.assertFalse(ok)
            self.assertEqual(code, "sig_missing")

            # 4. Invalid signature (minisign exit != 0) -> fail-closed
            def fake_fail_runner(cmd, **_kwargs):
                self.assertEqual(cmd[0], "/usr/bin/minisign")
                return subprocess.CompletedProcess(cmd, 1, "", "Signature verification failed")

            ok, code, detail = safebox_gui.verify_minisign_signature(
                sums_file,
                sig_file,
                pubkey=self._TEST_PUBKEY,
                which=lambda _n: "/usr/bin/minisign",
                runner=fake_fail_runner,
            )
            self.assertFalse(ok)
            self.assertEqual(code, "invalid_signature")
            self.assertIn("Signature verification failed", detail)

            # 5. Valid signature (minisign exit == 0) -> verified
            seen_cmds = []

            def fake_ok_runner(cmd, **_kwargs):
                seen_cmds.append(cmd)
                return subprocess.CompletedProcess(cmd, 0, "Signature and comment signature verified", "")

            ok, code, _ = safebox_gui.verify_minisign_signature(
                sums_file,
                sig_file,
                pubkey=self._TEST_PUBKEY,
                which=lambda _n: "/usr/bin/minisign",
                runner=fake_ok_runner,
            )
            self.assertTrue(ok)
            self.assertEqual(code, "verified")
            self.assertEqual(
                seen_cmds[0],
                ["/usr/bin/minisign", "-V", "-P", self._TEST_PUBKEY, "-m", sums_file, "-x", sig_file],
            )

    def test_deb_updater_fail_closed_on_missing_minisign_missing_sig_and_bad_sig(self):
        import hashlib
        from unittest import mock

        gui = safebox_gui.SafeBoxGUI.__new__(safebox_gui.SafeBoxGUI)
        deb_name = "safebox_2.7.4-1_debian12_amd64.deb"
        deb_bytes = b"fake-deb-payload"
        deb_sha = hashlib.sha256(deb_bytes).hexdigest()
        sums_bytes = f"{deb_sha}  {deb_name}\n".encode("utf-8")
        sig_bytes = b"untrusted comment: sig\nRWfake\n"
        base_url = "https://github.com/winexee/safebox/releases/download/v2.7.4"
        assets_with_sig = {
            deb_name: f"{base_url}/{deb_name}",
            "SHA256SUMS.txt": f"{base_url}/SHA256SUMS.txt",
            "SHA256SUMS.txt.minisig": f"{base_url}/SHA256SUMS.txt.minisig",
        }
        assets_without_sig = {
            deb_name: f"{base_url}/{deb_name}",
            "SHA256SUMS.txt": f"{base_url}/SHA256SUMS.txt",
        }

        def fake_download(url, dest_path, _max_bytes):
            if url.endswith(".minisig"):
                data = sig_bytes
            elif url.endswith("SHA256SUMS.txt"):
                data = sums_bytes
            else:
                data = deb_bytes
            with open(dest_path, "wb") as fh:
                fh.write(data)

        # Case A: Pubkey configured + minisign missing -> fails before pkexec
        with (
            mock.patch.object(safebox_gui, "SAFEBOX_RELEASE_PUBKEY", self._TEST_PUBKEY),
            mock.patch.object(safebox_gui, "fetch_latest_release_manifest", return_value=("2.7.4", assets_with_sig, None)),
            mock.patch.object(safebox_gui.shutil, "which", side_effect=lambda name: "/usr/bin/pkexec" if name == "pkexec" else None),
            mock.patch.object(safebox_gui.subprocess, "run") as mock_run,
        ):
            ok, msg = gui._execute_verified_deb_update("debian12", "2.7.4", "tr")
            self.assertFalse(ok)
            self.assertIn("minisign", msg)
            mock_run.assert_not_called()

        # Case B: Pubkey configured + minisign present + SHA256SUMS.txt.minisig missing -> fail-closed
        with (
            mock.patch.object(safebox_gui, "SAFEBOX_RELEASE_PUBKEY", self._TEST_PUBKEY),
            mock.patch.object(safebox_gui, "fetch_latest_release_manifest", return_value=("2.7.4", assets_without_sig, None)),
            mock.patch.object(safebox_gui.shutil, "which", return_value="/usr/bin/tool"),
            mock.patch.object(safebox_gui.subprocess, "run") as mock_run,
        ):
            ok, msg = gui._execute_verified_deb_update("debian12", "2.7.4", "en")
            self.assertFalse(ok)
            self.assertIn("SHA256SUMS.txt.minisig", msg)
            mock_run.assert_not_called()

        # Case C: Pubkey configured + invalid signature -> fail-closed, pkexec NEVER runs
        with (
            mock.patch.object(safebox_gui, "SAFEBOX_RELEASE_PUBKEY", self._TEST_PUBKEY),
            mock.patch.object(safebox_gui, "fetch_latest_release_manifest", return_value=("2.7.4", assets_with_sig, None)),
            mock.patch.object(safebox_gui, "_download_bounded_url", side_effect=fake_download),
            mock.patch.object(safebox_gui, "verify_minisign_signature", return_value=(False, "invalid_signature", "bad sig")),
            mock.patch.object(safebox_gui.shutil, "which", return_value="/usr/bin/tool"),
            mock.patch.object(safebox_gui.subprocess, "run") as mock_run,
        ):
            ok, msg = gui._execute_verified_deb_update("debian12", "2.7.4", "en")
            self.assertFalse(ok)
            self.assertIn("Ed25519", msg)
            mock_run.assert_not_called()

        # Case D: Pubkey configured + valid signature + valid SHA-256 -> succeeds with signed message
        with (
            mock.patch.object(safebox_gui, "SAFEBOX_RELEASE_PUBKEY", self._TEST_PUBKEY),
            mock.patch.object(safebox_gui, "fetch_latest_release_manifest", return_value=("2.7.4", assets_with_sig, None)),
            mock.patch.object(safebox_gui, "_download_bounded_url", side_effect=fake_download),
            mock.patch.object(safebox_gui, "verify_minisign_signature", return_value=(True, "verified", "")),
            mock.patch.object(safebox_gui.shutil, "which", return_value="/usr/bin/tool"),
            mock.patch.object(safebox_gui.subprocess, "run", return_value=subprocess.CompletedProcess(["pkexec"], 0, "", "")) as mock_run,
        ):
            ok, msg = gui._execute_verified_deb_update("debian12", "2.7.4", "en")
            self.assertTrue(ok, msg)
            self.assertIn("Ed25519 signature verified", msg)
            mock_run.assert_called_once()

    def test_workflows_and_supply_chain_doc_present(self):
        with open(os.path.join(REPO_ROOT, ".github", "workflows", "release.yml"), encoding="utf-8") as fh:
            rel_txt = fh.read()
        self.assertIn("safebox-sbom.cdx.json", rel_txt)
        self.assertIn("SHA256SUMS.txt.minisig", rel_txt)
        self.assertIn("MINISIGN_SECRET_KEY", rel_txt)
        self.assertIn("attest-build-provenance", rel_txt)

        with open(os.path.join(REPO_ROOT, ".github", "workflows", "ci.yml"), encoding="utf-8") as fh:
            ci_txt = fh.read()
        self.assertIn("supply-chain-audit", ci_txt)
        self.assertIn("cargo audit", ci_txt)

        doc_path = os.path.join(REPO_ROOT, "docs", "SUPPLY_CHAIN.md")
        self.assertTrue(os.path.isfile(doc_path))
        with open(doc_path, encoding="utf-8") as fh:
            doc_txt = fh.read()
        self.assertIn("minisign -G", doc_txt)
        self.assertIn("MINISIGN_SECRET_KEY", doc_txt)
        self.assertIn("SAFEBOX_RELEASE_PUBKEY", doc_txt)


class TestRootfsManagementAndDisplayBackend(unittest.TestCase):
    def test_rootfs_cli_info_verify_clean_cache_and_wayland_backend_unsupported(self):
        core_bin = safebox_gui_state.resolve_bin("safebox-core")
        if not os.path.isfile(core_bin):
            self.skipTest("safebox-core binary not built yet")

        with tempfile.TemporaryDirectory() as tmp:
            env = os.environ.copy()
            env["HOME"] = tmp
            env["XDG_RUNTIME_DIR"] = os.path.join(tmp, "run")
            os.makedirs(env["XDG_RUNTIME_DIR"], mode=0o700, exist_ok=True)

            rf = os.path.join(tmp, "rootfs")
            os.makedirs(os.path.join(rf, "bin"), exist_ok=True)
            os.makedirs(os.path.join(rf, "usr", "bin"), exist_ok=True)
            os.makedirs(os.path.join(rf, "etc"), exist_ok=True)
            with open(os.path.join(rf, ".safebox-rootfs-complete"), "w", encoding="utf-8") as f:
                f.write("ok\n")
            for rel in ("bin/bash", "usr/bin/xfce4-session"):
                p = os.path.join(rf, rel)
                with open(p, "w", encoding="utf-8") as f:
                    f.write("#!/bin/sh\n")
                os.chmod(p, 0o755)
            with open(os.path.join(rf, "etc", "os-release"), "w", encoding="utf-8") as f:
                f.write('PRETTY_NAME="Debian 12 Test"\n')

            res = subprocess.run(
                [core_bin, "rootfs", "info", "--json", "--rootfs", rf],
                env=env,
                capture_output=True,
                text=True,
                timeout=15,
                check=False,
            )
            self.assertEqual(res.returncode, 0, res.stderr)
            info = json.loads(res.stdout)
            self.assertTrue(info["healthy"])
            self.assertEqual(info["version"], "Debian 12 Test")
            self.assertFalse(info["backup_available"])
            self.assertFalse(info["session_active"])

            # Verify status --json exposes display_backend=x11 and wayland_supported=False
            st = subprocess.run(
                [core_bin, "status", "--json", "--rootfs", rf],
                env=env,
                capture_output=True,
                text=True,
                timeout=15,
                check=False,
            )
            self.assertEqual(st.returncode, 0, st.stderr)
            st_json = json.loads(st.stdout)
            self.assertEqual(st_json["display_backend"], "x11")
            self.assertFalse(st_json["wayland_supported"])

            # Wayland backend fails closed with explicit unsupported error
            wl = subprocess.run(
                [core_bin, "--display-backend", "wayland", "--mode", "host", "1", "1", "800x600", "0", "0", "0", "1"],
                env=env,
                capture_output=True,
                text=True,
                timeout=15,
                check=False,
            )
            self.assertNotEqual(wl.returncode, 0)
            combined = (wl.stdout or "") + "\n" + (wl.stderr or "")
            self.assertIn("Wayland", combined)
            self.assertIn("henüz tam desteklenmiyor", combined)


if __name__ == "__main__":
    unittest.main()
