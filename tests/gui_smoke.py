#!/usr/bin/env python3
# -*- coding: utf-8 -*-
"""Headless GTK4/Libadwaita GUI smoke test for SafeBox (run under xvfb-run)."""

import os
import sys
import tempfile

REPO_ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
SHARE_DIR = os.path.join(REPO_ROOT, "usr", "share", "safebox")
if SHARE_DIR not in sys.path:
    sys.path.insert(0, SHARE_DIR)

import safebox_gui
import safebox_gui_state


def verify_translations():
    en_keys = set(safebox_gui_state.TRANSLATIONS["en"])
    tr_keys = set(safebox_gui_state.TRANSLATIONS["tr"])
    assert en_keys == tr_keys, f"Translation key mismatch: en^tr={en_keys ^ tr_keys}"
    assert "security_profile_choose" not in en_keys, "Placeholder profile item must be removed"
    for lang in ("en", "tr"):
        for key, text in safebox_gui_state.TRANSLATIONS[lang].items():
            assert isinstance(text, str) and text.strip(), f"Empty translation: {lang}.{key}"


def main():
    verify_translations()

    import gi

    gi.require_version("Gtk", "4.0")
    gi.require_version("Adw", "1")
    gi.require_version("Gdk", "4.0")
    gi.require_version("Gio", "2.0")
    from gi.repository import Adw, Gdk, Gio, GLib, Gtk

    assert Gtk.get_major_version() == 4, f"Expected GTK 4, got {Gtk.get_major_version()}"
    assert Adw.get_major_version() == 1, f"Expected Adw 1, got {Adw.get_major_version()}"

    safebox_gui._GTK = (Gtk, Adw, GLib, Gdk)
    safebox_gui.GLib = GLib

    with tempfile.TemporaryDirectory() as isolated_home:
        config_home = os.path.join(isolated_home, "config")
        runtime_home = os.path.join(isolated_home, "run")
        os.makedirs(os.path.join(config_home, "safebox"), exist_ok=True)
        os.makedirs(runtime_home, mode=0o700, exist_ok=True)
        # Pre-seed settings with injected security-expanding flags to verify session-only loading.
        import json

        with open(os.path.join(config_home, "safebox", "settings.json"), "w", encoding="utf-8") as sf:
            json.dump(
                {
                    "language": "tr",
                    "appearance": "system",
                    "network": True,
                    "audio": True,
                    "shared_folder": True,
                    "seccomp": False,
                },
                sf,
            )

        previous_env = {
            key: os.environ.get(key)
            for key in (
                "XDG_CONFIG_HOME",
                "XDG_RUNTIME_DIR",
                "WAYLAND_DISPLAY",
                "GDK_BACKEND",
                "GSK_RENDERER",
                "NO_AT_BRIDGE",
                "SNAP",
                "SNAP_VERSION",
                "SAFEBOX_DISABLE_UPDATE_CHECK",
            )
        }
        os.environ["XDG_CONFIG_HOME"] = config_home
        os.environ["XDG_RUNTIME_DIR"] = runtime_home
        os.environ["SAFEBOX_DISABLE_UPDATE_CHECK"] = "1"
        os.environ.pop("WAYLAND_DISPLAY", None)
        os.environ.pop("SNAP", None)
        os.environ.pop("SNAP_VERSION", None)
        if os.environ.get("DISPLAY") and "GDK_BACKEND" not in os.environ:
            os.environ["GDK_BACKEND"] = "x11"
        os.environ.setdefault("GSK_RENDERER", "cairo")
        os.environ["NO_AT_BRIDGE"] = "1"

        errors = []
        app = Adw.Application(
            application_id="com.winexe.safebox.SmokeTest",
            flags=Gio.ApplicationFlags.NON_UNIQUE,
        )

        def on_activate(application):
            gui = None
            try:
                display = Gdk.Display.get_default()
                assert display is not None, "Gdk.Display.get_default() returned None (display required)"

                gui = safebox_gui.SafeBoxGUI(application)
                gui.window.present()

                assert gui.version == safebox_gui_state.get_app_version()
                assert f"SafeBox {gui.version}" == gui.window.get_title()
                assert gui.resolutions
                assert gui.res_combo.get_selected() < len(gui.resolutions)
                assert "1920x1080" not in gui.resolutions or (
                    gui.screen_workarea[0] >= 1920 + safebox_gui_state.XEPHYR_FRAME_WIDTH_MARGIN
                    and gui.screen_workarea[1] >= 1080 + safebox_gui_state.XEPHYR_FRAME_HEIGHT_MARGIN
                )
                assert safebox_gui_state.available_resolutions(1366, 669) == (
                    "800x600",
                    "1024x576",
                )
                assert safebox_gui_state.available_resolutions(1366, 669, (1366, 768)) == (
                    "800x600",
                    "1024x576",
                    "1024x768",
                    "1280x720",
                    "1366x768",
                )
                assert (
                    safebox_gui_state.fit_resolution_to_workarea("1366x768", 1366, 669)
                    == "1024x576"
                )
                assert (gui.ram_min_mb, gui.ram_max_mb) == safebox_gui_state.ram_mb_bounds()

                expected_pages = ("overview", "resources", "permissions", "console", "settings", "about")
                for name in expected_pages:
                    assert gui.pages.get_child_by_name(name) is not None, f"Missing UI page: {name}"

                assert Adw.StyleManager.get_default().get_color_scheme() == Adw.ColorScheme.DEFAULT
                assert gui.language == "tr"
                assert gui.btn_start.get_label() == safebox_gui_state.translate("tr", "start")
                assert gui.btn_start.get_parent() is gui.overview_status_actions
                assert gui.btn_overview_diagnostics.get_parent() is gui.overview_status_actions
                assert gui.btn_overview_diagnostics.get_next_sibling() is gui.btn_start
                assert gui.window_title.get_subtitle() == safebox_gui_state.translate("tr", "subtitle")

                def find_label_with_text(widget, expected_text):
                    if (
                        isinstance(widget, Gtk.Label)
                        and widget.get_text() == expected_text
                        and widget.get_mapped()
                    ):
                        return widget
                    child = widget.get_first_child()
                    while child is not None:
                        found = find_label_with_text(child, expected_text)
                        if found is not None:
                            return found
                        child = child.get_next_sibling()
                    return None

                def wait_layout_and_check(expected_text):
                    import time

                    ctx = GLib.MainContext.default()
                    lbl = None
                    for _ in range(60):
                        while ctx.pending():
                            ctx.iteration(False)
                        lbl = find_label_with_text(gui.sandbox_mode_combo, expected_text)
                        if lbl is not None and lbl.get_width() > 0:
                            break
                        time.sleep(0.01)
                    assert lbl is not None, f"Missing visible ComboRow label {expected_text!r}"
                    _min_w, nat_w, _b1, _b2 = lbl.measure(Gtk.Orientation.HORIZONTAL, -1)
                    alloc_w = lbl.get_width()
                    assert alloc_w >= nat_w, (
                        f"Sandbox mode label {expected_text!r} truncated: alloc={alloc_w} < nat={nat_w}"
                    )

                # Fail-closed default: Isolated RootFS is always selected unless the user chooses Host RO.
                expected_mode = "rootfs"
                assert gui.sandbox_mode_combo.get_selected() == 1
                gui.nav_list.select_row(gui.nav_rows[4])
                wait_layout_and_check(
                    safebox_gui_state.translate("tr", f"sandbox_mode_{expected_mode}")
                )

                gui.language_combo.set_selected(1)
                assert gui.language == "en"
                assert gui.btn_start.get_label() == safebox_gui_state.translate("en", "start")
                assert gui.window_title.get_subtitle() == safebox_gui_state.translate("en", "subtitle")
                assert gui.about_updates_group.get_title() == "Version &amp; Updates" or gui.about_updates_group.get_title() == "Version & Updates"
                assert gui.about_version_row.get_title() == "Version"
                assert gui.btn_check_updates.get_label() == "Check for Updates"
                assert gui.btn_apply_update.get_label() == "Update"
                wait_layout_and_check(
                    safebox_gui_state.translate("en", f"sandbox_mode_{expected_mode}")
                )

                gui.language_combo.set_selected(0)
                assert gui.language == "tr"
                assert gui.btn_start.get_label() == safebox_gui_state.translate("tr", "start")
                assert gui.about_updates_group.get_title() == "Sürüm ve Güncelleme"
                assert gui.about_version_row.get_title() == "Sürüm"
                assert not gui.about_version_row.get_use_markup()
                assert gui.about_integrity_row is not None
                assert not gui.about_integrity_row.get_use_markup()
                assert "SHA-256" in (gui.about_integrity_row.get_subtitle() or "")
                assert "imza doğrulandı" not in (gui.about_integrity_row.get_subtitle() or "").lower()
                assert gui.btn_check_updates.get_label() == "Güncellemeleri Kontrol Et"
                assert gui.btn_apply_update.get_label() == "Güncelle"
                assert not gui.btn_apply_update.get_visible()
                gui._apply_update_check_result(gui.version, None)
                assert gui.sidebar_footer_status.has_css_class("sb-update-current")
                assert not gui.btn_apply_update.get_visible()
                gui._apply_update_check_result("99.0.0", None)
                assert gui.sidebar_footer_status.has_css_class("sb-update-outdated")
                assert gui.btn_apply_update.get_visible()
                gui._apply_update_check_result(None, "offline")
                assert not gui.sidebar_footer_status.has_css_class("sb-update-current")
                assert not gui.sidebar_footer_status.has_css_class("sb-update-outdated")
                assert not gui.btn_apply_update.get_visible()
                # At startup, no security profile is pre-selected until the user chooses one.
                assert gui.selected_profile is None
                assert gui.active_profile_name is None
                assert (
                    safebox_gui_state.translate("tr", "active_profile_none")
                    in gui.profile_badge.get_text()
                )
                assert gui.profile_combo.get_selected() == 0
                assert gui.profile_combo.get_model().get_string(0) == "—"
                # Verify injected persisted permissions were discarded (session-only defaults).
                assert not gui.chk_net.get_active()
                assert not gui.chk_audio.get_active()
                assert not gui.chk_share.get_active()
                assert not gui.chk_experimental_writable.get_active()
                assert not gui.chk_experimental_sudo.get_active()
                assert gui.chk_seccomp.get_active()
                assert gui.clipboard_combo.get_selected() == 0
                assert not gui.clipboard_warning_badge.get_visible()
                assert "RAM" in (gui.ram_row.get_subtitle() or "")
                assert gui.cpu_combo.get_value() >= 1
                assert gui.ram_stepper.get_value() >= gui.ram_min_mb
                assert gui.btn_fullscreen is not None
                assert not gui.chk_start_fullscreen.get_active()

                # Verify conflict gating: Network ON disables & clears strict-seccomp, restores when OFF.
                gui.chk_net.set_active(False)
                gui.chk_strict_seccomp.set_active(True)
                gui.chk_net.set_active(True)
                assert not gui.chk_strict_seccomp.get_sensitive()
                assert not gui.chk_strict_seccomp.get_active()
                gui.chk_net.set_active(False)
                assert gui.chk_strict_seccomp.get_sensitive()
                assert gui.chk_strict_seccomp.get_active()
                gui.chk_strict_seccomp.set_active(False)

                # Verify conflict gating: experimental_sudo ON disables & clears landlock, restores when OFF.
                gui.chk_landlock.set_active(True)
                gui.chk_experimental_sudo.set_active(True)
                assert not gui.chk_landlock.get_sensitive()
                assert not gui.chk_landlock.get_active()
                gui.chk_experimental_sudo.set_active(False)
                assert gui.chk_landlock.get_sensitive()
                assert gui.chk_landlock.get_active()
                gui.chk_landlock.set_active(False)

                # Verify share + quarantine overlap note.
                gui.chk_share.set_active(True)
                gui.chk_quarantine_export.set_active(True)
                assert "karantina" in (gui.chk_quarantine_export._row.get_subtitle() or "").lower()
                gui.chk_share.set_active(False)
                gui.chk_quarantine_export.set_active(False)

                # Verify 4-mode clipboard sharing dropdown and risky-mode warning badge.
                clip_model = gui.clipboard_combo.get_model()
                assert clip_model.get_n_items() == 4, clip_model.get_n_items()
                gui.clipboard_combo.set_selected(2)
                assert gui.clipboard_warning_badge.get_visible()
                gui.clipboard_combo.set_selected(3)
                assert gui.clipboard_warning_badge.get_visible()
                gui.clipboard_combo.set_selected(1)
                assert not gui.clipboard_warning_badge.get_visible()
                gui.clipboard_combo.set_selected(0)
                assert not gui.clipboard_warning_badge.get_visible()

                # Verify profile_combo has unselected sentinel before choice, no verbose placeholder.
                profile_model = gui.profile_combo.get_model()
                assert profile_model.get_n_items() == 4, profile_model.get_n_items()
                profile_labels = [profile_model.get_string(i) for i in range(4)]
                for forbidden in ("Profil seçin", "Choose a profile"):
                    assert all(forbidden not in label for label in profile_labels), profile_labels
                desktop_model = gui.desktop_environment_combo.get_model()
                assert desktop_model.get_n_items() == 1, desktop_model.get_n_items()
                assert desktop_model.get_string(0) == "XFCE", desktop_model.get_string(0)
                assert gui.desktop_environment_combo.get_selected() == 0
                assert gui.host_mode_notice.get_visible() == (expected_mode == "host")

                # Verify profile transitions None -> Esnek (3) -> Sıkı (1) -> Dengeli (2) on RootFS without GObject re-entrancy.
                gui.clipboard_combo.set_selected(2)
                gui.profile_combo.set_selected(3)
                assert gui.selected_profile == "dev"
                assert gui.active_profile_name == "dev", gui.active_profile_name
                assert gui.profile_combo.get_model().get_n_items() == 4
                assert gui.profile_combo.get_selected() == 3
                assert gui.sandbox_mode_combo.get_selected() == 1
                assert gui.chk_net.get_active()
                assert gui.chk_audio.get_active()
                assert gui.chk_experimental_writable.get_active()
                assert not gui.chk_share.get_active()
                assert not gui.chk_experimental_sudo.get_active()
                assert gui.clipboard_combo.get_selected() == 0

                gui.profile_combo.set_selected(1)
                assert gui.selected_profile == "strict"
                assert gui.active_profile_name == "strict", gui.active_profile_name
                assert gui.profile_combo.get_selected() == 1
                assert gui.sandbox_mode_combo.get_selected() == 1

                # Verify 4th "Custom / Özel" security profile pill button behavior.
                assert list(gui.profile_buttons.keys()) == ["strict", "balanced", "dev", "custom"]
                assert gui.profile_buttons["strict"].get_active()
                assert not gui.profile_buttons["custom"].get_active()
                # Modifying a permission switch after Strict automatically activates Custom + hint.
                gui.chk_net.set_active(True)
                assert gui.active_profile_name == "custom", gui.active_profile_name
                assert gui.profile_buttons["custom"].get_active()
                assert not gui.profile_buttons["strict"].get_active()
                assert gui.profile_segment_row.get_subtitle() == safebox_gui_state.translate(
                    gui.language, "security_profile_custom_hint"
                )
                # Clicking Strict resets switches back to Strict defaults.
                gui.profile_buttons["strict"].set_active(True)
                assert gui.active_profile_name == "strict", gui.active_profile_name
                assert not gui.chk_net.get_active()
                assert gui.profile_buttons["strict"].get_active()
                assert not gui.profile_buttons["custom"].get_active()
                # Clicking Custom directly preserves current switch states, updates badge CSS,
                # and survives TR <-> EN language transitions without snapping back to Strict.
                gui.profile_combo.set_selected(0)
                assert gui.profile_badge.has_css_class("warning-pill")
                gui.profile_buttons["custom"].set_active(True)
                assert gui.active_profile_name == "custom", gui.active_profile_name
                assert not gui.chk_net.get_active()
                assert gui.profile_buttons["custom"].get_active()
                assert gui.profile_badge.has_css_class("status-pill")
                assert not gui.profile_badge.has_css_class("warning-pill")
                orig_lang_idx = gui.language_combo.get_selected()
                alt_lang_idx = 1 if orig_lang_idx == 0 else 0
                gui.language_combo.set_selected(alt_lang_idx)
                assert gui.active_profile_name == "custom", gui.active_profile_name
                assert gui.profile_buttons["custom"].get_active()
                assert gui.profile_segment_row.get_subtitle() == safebox_gui_state.translate(
                    gui.language, "security_profile_custom_hint"
                )
                gui.language_combo.set_selected(orig_lang_idx)
                assert gui.active_profile_name == "custom", gui.active_profile_name
                assert gui.profile_buttons["custom"].get_active()
                assert gui.profile_segment_row.get_subtitle() == safebox_gui_state.translate(
                    gui.language, "security_profile_custom_hint"
                )
                gui.chk_net.set_active(True)
                assert gui.profile_badge.has_css_class("warning-pill")
                # Restore Strict before continuing existing smoke checks.
                gui.profile_buttons["strict"].set_active(True)
                assert gui.active_profile_name == "strict", gui.active_profile_name
                assert not gui.chk_net.get_active()
                assert not gui.chk_audio.get_active()
                assert not gui.chk_share.get_active()
                assert gui.clipboard_combo.get_selected() == 0
                assert not gui.chk_experimental_writable.get_active()
                assert not gui.chk_experimental_sudo.get_active()
                assert not gui.host_mode_notice.get_visible()

                gui.profile_combo.set_selected(2)
                assert gui.selected_profile == "balanced"
                assert gui.active_profile_name == "balanced", gui.active_profile_name
                assert gui.profile_combo.get_selected() == 2
                assert gui.sandbox_mode_combo.get_selected() == 1
                assert gui.chk_net.get_active()
                assert gui.chk_audio.get_active()
                assert not gui.chk_share.get_active()
                assert not gui.chk_experimental_writable.get_active()
                assert not gui.chk_experimental_sudo.get_active()
                assert gui.chk_share.get_sensitive()
                assert gui.chk_experimental_writable.get_sensitive()
                assert gui.chk_experimental_sudo.get_sensitive()
                assert not gui.host_mode_notice.get_visible()
                gui.chk_seccomp.set_active(False)
                assert gui.active_profile_name == "custom"
                assert gui.seccomp_warning_badge.get_visible()
                gui.chk_seccomp.set_active(True)
                assert not gui.seccomp_warning_badge.get_visible()
                assert gui.active_profile_name == "balanced"
                assert gui.profile_combo.get_selected() == 2

                # Manual switch to Host (Fast Read-Only) mode must still lock share/OverlayFS/sudo fail-closed.
                gui.sandbox_mode_combo.set_selected(0)
                assert gui.host_mode_notice.get_visible()
                assert not gui.chk_share.get_sensitive()
                assert not gui.chk_experimental_writable.get_sensitive()
                assert not gui.chk_experimental_sudo.get_sensitive()
                gui.sandbox_mode_combo.set_selected(1)
                assert not gui.host_mode_notice.get_visible()

                # Verify RAM/CPU resource monitor updates (live values and fail-closed cgroup_error).
                gui._update_resource_monitor(
                    {
                        "running": True,
                        "cgroup_ok": True,
                        "memory_usage_bytes": 256 * 1024 * 1024,
                        "cpu_usage_usec": 1_000_000,
                    },
                    resample_cpu=True,
                )
                assert "256" in gui.memory_usage_value.get_text(), gui.memory_usage_value.get_text()
                gui._update_resource_monitor(
                    {
                        "running": True,
                        "cgroup_ok": False,
                        "cgroup_error": "missing memory.current",
                        "memory_usage_bytes": None,
                        "cpu_usage_usec": None,
                    },
                    resample_cpu=True,
                )
                cgroup_unavail = safebox_gui_state.translate("tr", "resource_cgroup_unavailable")
                assert gui.memory_usage_value.get_text() == cgroup_unavail
                assert gui.cpu_usage_value.get_text() == cgroup_unavail
                gui._update_resource_monitor({"running": False})

                # Verify single dynamic Start/Stop button states and hero card title/footer transitions across idle, starting, and running.
                gui._busy_starting = True
                gui._status_data = {"running": False, "host_mode_ok": True, "rootfs_ok": True}
                gui._update_status_labels()
                assert gui.btn_start.get_sensitive()
                assert gui.btn_start.get_label() == safebox_gui_state.translate("tr", "stop")
                assert gui.overview_status_title.get_text() == "Sanal alan başlatılıyor…"
                gui._status_data = {
                    "running": True,
                    "host_mode_ok": True,
                    "rootfs_ok": True,
                    "display": ":10",
                }
                gui._update_status_labels()
                assert not gui._busy_starting, "_busy_starting must clear once running=True"
                assert gui.btn_start.get_sensitive()
                assert gui.btn_start.get_label() == safebox_gui_state.translate("tr", "stop")
                assert gui.overview_status_title.get_text() == "Sanal alan çalışıyor"
                assert ":10" in gui.overview_footer.get_text()
                gui._status_data = {"running": False, "host_mode_ok": True, "rootfs_ok": True}
                gui._update_status_labels()
                assert gui.btn_start.get_sensitive()
                assert gui.btn_start.get_label() == safebox_gui_state.translate("tr", "start")
                assert gui.overview_status_title.get_text() == "Oturum başlatılmaya hazır"

                # Verify exit 107 error visibility in console buffer.
                gui.on_sandbox_finished(107)
                buf = gui.console_view.get_buffer()
                console_text = buf.get_text(buf.get_start_iter(), buf.get_end_iter(), True)
                assert "107" in console_text, f"Expected exit 107 message in console: {console_text!r}"
                assert gui.btn_start.get_sensitive()

                # Verify multi-file transfer queue UI and drag-and-drop widget exist.
                assert gui.import_drop_zone is not None
                assert gui.import_queue_list is not None
                assert not gui.import_queue_list.get_visible()
                assert not gui.btn_import_start.get_visible()

                sample_file = os.path.join(isolated_home, "sample.txt")
                sample_dir = os.path.join(isolated_home, "sample_dir")
                with open(sample_file, "wb") as sf_out:
                    sf_out.write(b"smoke test payload")
                os.mkdir(sample_dir)
                gui.enqueue_cli_import_paths([sample_file, sample_dir])
                gui._transfer_queue.wait_idle(timeout=5.0)
                gui._refresh_transfer_queue_ui()
                counts = gui._transfer_queue.counts()
                assert counts["completed"] == 1, counts
                assert counts["rejected"] == 1, counts
                assert gui.import_queue_list.get_visible()
                assert gui.btn_import_start.get_visible()
                gui._on_clear_transfer_queue_clicked()
                assert not gui.import_queue_list.get_visible()

                # Verify optional session security report defaults OFF and toggles cleanly.
                assert not gui.session_report_enabled
                assert not gui.session_report_switch.get_active()
                assert not gui.btn_export_report_json.get_sensitive()
                assert not gui.btn_export_report_pdf.get_sensitive()
                gui.session_report_switch.set_active(True)
                assert gui.session_report_enabled
                tracker = safebox_gui_state.SessionSecurityReportTracker(
                    safebox_version=gui.version,
                    security_profile="strict",
                    sandbox_mode="rootfs",
                    configured_ram_mb=2048,
                    configured_cpu_cores=2,
                    mechanisms={},
                    open_permissions={},
                )
                gui._last_session_report = tracker.finalize(shutdown_status="normal", exit_code=0)
                gui._refresh_session_report_ui()
                assert gui.btn_export_report_json.get_sensitive()
                assert gui.btn_export_report_pdf.get_sensitive()
                gui.session_report_switch.set_active(False)
                assert not gui.session_report_enabled

                # Verify RootFS Management Center widgets, backup gating, and active-session locking.
                assert gui.rootfs_mgmt_group is not None
                assert gui.btn_rootfs_verify is not None
                assert gui.btn_rootfs_clean_cache is not None
                assert gui.btn_rootfs_rollback is not None
                assert not gui.btn_rootfs_rollback.get_sensitive()

                gui._rootfs_info = {
                    "kind": "directory",
                    "version": "Ubuntu 24.04 LTS",
                    "healthy": True,
                    "issues": [],
                    "rootfs_bytes": 512 * 1024 * 1024,
                    "cache_bytes": 16 * 1024 * 1024,
                    "components_present": ["bash", "xfce4-session"],
                    "components_missing": [],
                    "package_count": 320,
                    "backup_available": True,
                    "session_active": False,
                }
                gui._status_data = {"running": False}
                gui._sync_rootfs_mgmt_ui()
                assert gui.btn_rootfs_clean_cache.get_sensitive()
                assert gui.btn_rootfs_rollback.get_sensitive()
                assert not gui.rootfs_active_lock_notice.get_visible()
                assert "Ubuntu 24.04 LTS" in (gui.rootfs_version_row.get_subtitle() or "")

                # Active session must lock dangerous RootFS maintenance actions and show notice.
                gui._status_data = {"running": True}
                gui._sync_rootfs_mgmt_ui()
                assert not gui.btn_rootfs_clean_cache.get_sensitive()
                assert not gui.btn_rootfs_rollback.get_sensitive()
                assert gui.rootfs_active_lock_notice.get_visible()
                gui._status_data = {"running": False}
                gui._sync_rootfs_mgmt_ui()

                gui.appearance_combo.set_selected(1)
                assert not gui.window.has_css_class("light")
                gui.appearance_combo.set_selected(2)
                assert gui.window.has_css_class("light")
                gui.appearance_combo.set_selected(0)
                gui._copy_log(None)
                gui.cmd_entry.set_text("help")
                gui.on_run_command(None)
                for row in gui.nav_rows:
                    gui.nav_list.select_row(row)
            except BaseException as exc:  # pragma: no cover - surfaced below
                errors.append(exc)
            finally:
                def quit_cleanly():
                    try:
                        if gui is not None:
                            gui.window.close()
                            assert gui._poll_source_id is None, (
                                f"Polling timer leaked after close: {gui._poll_source_id}"
                            )
                    except BaseException as exc:  # pragma: no cover - surfaced below
                        errors.append(exc)
                    finally:
                        application.quit()
                    return False

                GLib.idle_add(quit_cleanly)

        def on_timeout():
            errors.append(TimeoutError("GUI smoke test timed out waiting for main loop exit"))
            app.quit()
            return False

        app.connect("activate", on_activate)
        timeout_id = GLib.timeout_add_seconds(15, on_timeout)
        try:
            exit_code = app.run([])
        finally:
            GLib.source_remove(timeout_id)
            for key, old_val in previous_env.items():
                if old_val is None:
                    os.environ.pop(key, None)
                else:
                    os.environ[key] = old_val

        assert exit_code == 0, f"Adw.Application exited with {exit_code}"
        if errors:
            raise errors[0]

    print(
        f"GUI smoke check passed (GTK {Gtk.get_major_version()}.{Gtk.get_minor_version()}, "
        f"Adw {Adw.get_major_version()}.{Adw.get_minor_version()}, TR/EN UI verified)"
    )


if __name__ == "__main__":
    main()
