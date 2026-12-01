#!/usr/bin/env python3
# -*- coding: utf-8 -*-
"""SafeBox GTK4 and Libadwaita desktop application."""

import getpass
import glob
import json
import os
import shlex
import shutil
import subprocess
import threading
import time

from safebox_gui_state import (
    DEFAULT_PERMISSIONS,
    DESKTOP_ENVIRONMENTS,
    RAM_LIMITS,
    RESOLUTIONS,
    SECURITY_PROFILES,
    SANDBOX_MODES,
    allowed_cpu_count,
    assess_watchdog_health,
    calculate_cpu_usage_percent,
    cpu_list_count,
    format_memory_usage,
    get_app_version,
    load_user_settings,
    parse_host_mode_status,
    resolve_bin,
    runtime_dir,
    security_profile_settings,
    save_user_settings,
    translate,
    validate_import_file_candidate,
)


_cpu_list_count = cpu_list_count
_allowed_cpu_count = allowed_cpu_count
get_runtime_dir = runtime_dir
_GTK = None


def is_error_log_line(message, is_error=False):
    """Return whether a console line should use the error color."""
    return bool(is_error) or str(message).lstrip().startswith(
        ("[HATA]", "[ERROR]", "[STDERR]", "✗")
    )


class SafeBoxGUI:
    def __init__(self, application):
        Gtk, Adw, GLib, Gdk = _GTK
        self.Gtk = Gtk
        self.Adw = Adw
        self.GLib = GLib
        self.Gdk = Gdk
        self.application = application
        self.user_settings = load_user_settings()
        self.language = self.user_settings["language"]
        self._appearance_index = ("system", "dark", "light").index(
            self.user_settings["theme"]
        )
        self.version = get_app_version()
        self.dev_mode = False
        self._busy_starting = False
        self._busy_installing = False
        self._busy_stopping = False
        self.watchdog_enabled = self.user_settings["watchdog_enabled"]
        self._last_cpu_sample = None
        self._import_file_dialog = None
        self._updating_settings = False
        self._status_data = {}
        self._status_refresh_pending = False
        self._watchdog_strikes = 0
        self._watchdog_state = "idle"
        self._watchdog_unresponsive = False
        self._watchdog_reason_key = None
        self._status_diagnostic = None
        self._last_status_diagnostic = None
        self._last_status_diagnostic_language = None
        self.translatable = []
        self.window = Adw.ApplicationWindow(application=application)
        self.window.set_default_size(1040, 720)
        self.window.set_title(f"SafeBox {self.version}")

        Adw.StyleManager.get_default().set_color_scheme(
            (
                Adw.ColorScheme.DEFAULT,
                Adw.ColorScheme.FORCE_DARK,
                Adw.ColorScheme.FORCE_LIGHT,
            )[self._appearance_index]
        )
        self._install_styles()
        Adw.StyleManager.get_default().connect("notify::dark", self._sync_theme_class)
        self._sync_theme_class()
        toolbar = Adw.ToolbarView()
        header = Adw.HeaderBar()
        self.window_title = Adw.WindowTitle.new(
            translate(self.language, "app_title"),
            translate(self.language, "subtitle"),
        )
        header.set_title_widget(self.window_title)
        self.navigation_button = Gtk.ToggleButton()
        self._bind(self.navigation_button, "set_label", "navigation")
        self.navigation_button.set_visible(False)
        self.navigation_button.connect("toggled", self._toggle_navigation_panel)
        header.pack_start(self.navigation_button)
        toolbar.add_top_bar(header)
        toolbar.set_content(self._create_navigation())
        self.window.set_content(toolbar)

        self.append_log(translate(self.language, "sandbox_ready_log", version=self.version))
        self.append_log("Komut listesini görmek için 'help' yazabilirsiniz.")
        self.refresh_status()
        GLib.timeout_add_seconds(2, self._poll_status)

    def _install_styles(self):
        css = """
        window, .background { background-color: #1E1F22; color: #E5E7EB; }
        .hero { background-color: #27292E; border: 1px solid #32353B; border-radius: 14px; padding: 22px; }
        .status-pill { background-color: alpha(#22C55E, 0.16); color: #22C55E; border-radius: 999px; padding: 5px 10px; }
        .warning-pill { background-color: alpha(#F59E0B, 0.16); color: #F59E0B; border-radius: 999px; padding: 4px 9px; }
        .permission-warning-pill { background-color: alpha(#F59E0B, 0.16); color: #F59E0B; border-radius: 999px; font-size: 11px; padding: 2px 8px; min-height: 0; }
        .muted { color: #9CA3AF; }
        .console-frame { background-color: #222429; border: 1px solid #32353B; border-radius: 12px; }
        .console { background-color: #222429; color: #E5E7EB; }
        button.suggested-action { background-color: #3B82F6; color: #F1F5F9; }
        window.light, .light .background { background-color: #F1F3F5; color: #25272B; }
        .light .hero { background-color: #FAFBFC; border-color: #D9DDE3; }
        .light .console-frame { background-color: #F7F8FA; border-color: #D9DDE3; }
        .light .console { background-color: #F7F8FA; color: #25272B; }
        """
        provider = self.Gtk.CssProvider()
        provider.load_from_data(css)
        self.Gtk.StyleContext.add_provider_for_display(
            self.Gdk.Display.get_default(),
            provider,
            self.Gtk.STYLE_PROVIDER_PRIORITY_APPLICATION,
        )

    def _bind(self, widget, method, key):
        self.translatable.append((widget, method, key))
        getattr(widget, method)(translate(self.language, key))
        return widget

    def _page_box(self):
        box = self.Gtk.Box(orientation=self.Gtk.Orientation.VERTICAL, spacing=16)
        for side in ("top", "bottom", "start", "end"):
            getattr(box, f"set_margin_{side}")(22)
        return box

    def _preferences_group(self, page, key):
        group = self.Adw.PreferencesGroup()
        self._bind(group, "set_title", key)
        group.set_margin_top(12)
        group.set_margin_bottom(12)
        page.append(group)
        return group

    def _action_row(self, group, title_key, subtitle_key):
        row = self.Adw.ActionRow()
        self._bind(row, "set_title", title_key)
        self._bind(row, "set_subtitle", subtitle_key)
        group.add(row)
        return row

    def _create_navigation(self):
        Gtk, Adw = self.Gtk, self.Adw
        self.pages = Gtk.Stack()
        self.pages.set_transition_type(Gtk.StackTransitionType.CROSSFADE)
        self.pages.set_transition_duration(160)

        self._build_overview()
        self._build_resources()
        self._build_permissions()
        self._build_console()
        self._build_settings()
        self._build_about()

        sidebar_box = Gtk.Box(orientation=Gtk.Orientation.VERTICAL, spacing=10)
        sidebar_box.set_margin_top(18)
        sidebar_box.set_margin_start(12)
        sidebar_box.set_margin_end(12)
        self.nav_list = Gtk.ListBox()
        self.nav_list.set_selection_mode(Gtk.SelectionMode.SINGLE)
        self.nav_list.add_css_class("navigation-sidebar")
        self.nav_rows = []
        for index, key in enumerate(
            ("overview", "resources", "permissions", "console", "settings", "about")
        ):
            row = Gtk.ListBoxRow()
            label = Gtk.Label(xalign=0)
            label.set_margin_top(12)
            label.set_margin_bottom(12)
            label.set_margin_start(14)
            label.set_margin_end(14)
            self._bind(label, "set_text", key)
            row.set_child(label)
            row.set_name(str(index))
            self.nav_rows.append(row)
            self.nav_list.append(row)
        self.nav_list.connect("row-selected", self._on_navigation_selected)
        sidebar_box.append(self.nav_list)

        split_view = Adw.NavigationSplitView()
        self.sidebar_page = Adw.NavigationPage(
            child=sidebar_box, title=translate(self.language, "navigation")
        )
        self.content_page = Adw.NavigationPage(
            child=self.pages, title=translate(self.language, "app_title")
        )
        split_view.set_sidebar(self.sidebar_page)
        split_view.set_content(self.content_page)
        self.split_view = split_view
        split_view.connect("notify::collapsed", self._on_split_collapsed)
        breakpoint = Adw.Breakpoint.new(
            Adw.BreakpointCondition.parse("max-width: 700sp")
        )
        breakpoint.add_setter(split_view, "collapsed", True)
        self.window.add_breakpoint(breakpoint)
        self.nav_list.select_row(self.nav_rows[0])
        return split_view

    def _build_overview(self):
        Gtk = self.Gtk
        page = self._page_box()
        hero = Gtk.Box(orientation=Gtk.Orientation.VERTICAL, spacing=12)
        hero.add_css_class("hero")
        hero.set_margin_top(4)
        title = Gtk.Label(label=f"SafeBox · {self.version}", xalign=0)
        title.add_css_class("title-1")
        hero.append(title)
        self.hero_description = Gtk.Label(xalign=0, wrap=True)
        self.hero_description.add_css_class("muted")
        self._bind(self.hero_description, "set_text", "hero_description")
        hero.append(self.hero_description)
        status_line = Gtk.Box(orientation=Gtk.Orientation.HORIZONTAL, spacing=10)
        self.status_badge = Gtk.Label()
        self.status_badge.add_css_class("status-pill")
        self.rootfs_badge = Gtk.Label()
        self.rootfs_badge.add_css_class("warning-pill")
        status_line.append(self.status_badge)
        status_line.append(self.rootfs_badge)
        hero.append(status_line)
        self.btn_start = Gtk.Button()
        self._bind(self.btn_start, "set_label", "start")
        self.btn_start.add_css_class("suggested-action")
        self.btn_start.set_halign(Gtk.Align.START)
        self.btn_start.connect("clicked", self.on_start_sandbox)
        hero.append(self.btn_start)
        self.btn_import_file = Gtk.Button()
        self._bind(self.btn_import_file, "set_label", "import_file")
        self.btn_import_file.set_halign(Gtk.Align.START)
        self.btn_import_file.connect("clicked", self._choose_import_file)
        hero.append(self.btn_import_file)
        self.btn_stop = Gtk.Button()
        self._bind(self.btn_stop, "set_label", "stop_sandbox")
        self.btn_stop.set_halign(Gtk.Align.START)
        self.btn_stop.set_visible(False)
        self.btn_stop.connect("clicked", self._stop_sandbox)
        hero.append(self.btn_stop)
        self.btn_install_rootfs = Gtk.Button()
        self._bind(self.btn_install_rootfs, "set_label", "install_rootfs")
        self.btn_install_rootfs.set_halign(Gtk.Align.START)
        self.btn_install_rootfs.connect("clicked", self._start_rootfs_install)
        hero.append(self.btn_install_rootfs)
        page.append(hero)

        security = self._preferences_group(page, "security_summary")
        for title_key, subtitle_key in (
            ("privacy", "privacy_description"),
            ("isolation", "isolation_description"),
            ("ephemeral", "ephemeral_description"),
            ("gpu", "gpu_description"),
            ("readonly", "readonly_description"),
        ):
            self._action_row(security, title_key, subtitle_key)
        self.pages.add_titled(page, "overview", translate(self.language, "overview"))

    def _combo_row(self, group, title_key, values, active):
        row = self.Adw.ComboRow()
        self._bind(row, "set_title", title_key)
        model = self.Gtk.StringList.new(values)
        row.set_model(model)
        row.set_selected(active)
        group.add(row)
        return row

    def _build_resources(self):
        Gtk, Adw = self.Gtk, self.Adw
        page = self._page_box()
        resources = self._preferences_group(page, "resource_settings")
        cpu_count = max(1, allowed_cpu_count())
        adjustment = Gtk.Adjustment(
            lower=1,
            upper=cpu_count,
            step_increment=1,
            page_increment=1,
            value=self.user_settings["cpu_limit"],
        )
        self.cpu_combo = Adw.SpinRow.new(adjustment, 1, 0)
        self._bind(self.cpu_combo, "set_title", "cpu")
        self.cpu_combo.set_digits(0)
        self.cpu_combo.connect("notify::value", self._on_resource_setting_changed)
        resources.add(self.cpu_combo)
        self.ram_combo = self._combo_row(
            resources,
            "memory",
            [f"{limit} GB" for limit in RAM_LIMITS],
            RAM_LIMITS.index(self.user_settings["ram_limit"]),
        )
        self.ram_combo.connect("notify::selected", self._on_resource_setting_changed)
        self.res_combo = self._combo_row(
            resources,
            "resolution",
            list(RESOLUTIONS),
            RESOLUTIONS.index(self.user_settings["resolution"]),
        )
        self.res_combo.connect("notify::selected", self._on_resource_setting_changed)

        monitor = self._preferences_group(page, "live_monitor")
        for title_key, attribute in (
            ("cpu_usage", "cpu_usage_value"),
            ("memory_usage", "memory_usage_value"),
        ):
            row = Adw.ActionRow()
            self._bind(row, "set_title", title_key)
            value = Gtk.Label(label=translate(self.language, "resource_sampling"))
            row.add_suffix(value)
            monitor.add(row)
            setattr(self, attribute, value)

        display = self._preferences_group(page, "display_settings")
        self.hardware_acceleration = Adw.SwitchRow()
        self._bind(self.hardware_acceleration, "set_title", "hardware_acceleration")
        self._bind(
            self.hardware_acceleration,
            "set_subtitle",
            "hardware_acceleration_description",
        )
        self.hardware_acceleration.set_active(DEFAULT_PERMISSIONS.hardware_acceleration)
        self.hardware_acceleration.set_sensitive(False)
        display.add(self.hardware_acceleration)
        self.pages.add_titled(page, "resources", translate(self.language, "resources"))

    def _permission_row(self, group, attribute, title_key, subtitle_key, enabled, warning):
        row = self.Adw.SwitchRow()
        self._bind(row, "set_title", title_key)
        self._bind(row, "set_subtitle", subtitle_key)
        row.set_active(enabled)
        group.add(row)
        setattr(self, attribute, row)
        if warning:
            badge = self.Gtk.Label()
            badge.add_css_class("permission-warning-pill")
            badge.set_valign(self.Gtk.Align.CENTER)
            self._bind(badge, "set_text", "high_impact")
            row.add_suffix(badge)
        return row

    def _build_permissions(self):
        page = self._page_box()
        group = self._preferences_group(page, "permission_settings")
        self.chk_seccomp = self._permission_row(
            group, "chk_seccomp", "seccomp", "seccomp_description",
            DEFAULT_PERMISSIONS.seccomp, False,
        )
        self.chk_net = self._permission_row(
            group, "chk_net", "network", "network_description",
            DEFAULT_PERMISSIONS.network, True,
        )
        self.chk_audio = self._permission_row(
            group, "chk_audio", "audio", "audio_description",
            DEFAULT_PERMISSIONS.audio, True,
        )
        self.chk_share = self._permission_row(
            group, "chk_share", "shared_folder", "shared_folder_description",
            DEFAULT_PERMISSIONS.shared_folder, True,
        )
        self.pages.add_titled(page, "permissions", translate(self.language, "permissions"))

    def _build_console(self):
        Gtk = self.Gtk
        page = self._page_box()
        heading = Gtk.Label(xalign=0)
        self._bind(heading, "set_text", "logs")
        heading.add_css_class("title-3")
        page.append(heading)
        frame = Gtk.Box(orientation=Gtk.Orientation.VERTICAL, spacing=8)
        frame.add_css_class("console-frame")
        frame.set_margin_top(8)
        self.console_view = Gtk.TextView()
        self.console_view.set_editable(False)
        self.console_view.set_monospace(True)
        self.console_view.set_wrap_mode(Gtk.WrapMode.WORD_CHAR)
        self.console_view.add_css_class("console")
        self.error_tag = self.console_view.get_buffer().create_tag("error")
        self._update_error_tag_color()
        for side in ("top", "bottom", "start", "end"):
            getattr(self.console_view, f"set_margin_{side}")(12)
        scroll = Gtk.ScrolledWindow()
        scroll.set_min_content_height(260)
        scroll.set_child(self.console_view)
        frame.append(scroll)
        actions = Gtk.Box(orientation=Gtk.Orientation.HORIZONTAL, spacing=8)
        self.copy_button = Gtk.Button()
        self._bind(self.copy_button, "set_label", "copy")
        self.copy_button.connect("clicked", self._copy_log)
        self.clear_button = Gtk.Button()
        self._bind(self.clear_button, "set_label", "clear")
        self.clear_button.connect("clicked", self._clear_log)
        self.refresh_button = Gtk.Button()
        self._bind(self.refresh_button, "set_label", "refresh")
        self.refresh_button.connect("clicked", self._refresh_diagnostics)
        for button in (self.copy_button, self.clear_button, self.refresh_button):
            actions.append(button)
        page.append(frame)
        actions.set_margin_top(8)
        page.append(actions)

        command = Gtk.Box(orientation=Gtk.Orientation.HORIZONTAL, spacing=8)
        command.set_margin_top(8)
        command_label = Gtk.Label()
        self._bind(command_label, "set_text", "command")
        command.append(command_label)
        self.cmd_entry = Gtk.Entry()
        self._bind(self.cmd_entry, "set_placeholder_text", "command_placeholder")
        self.cmd_entry.set_hexpand(True)
        self.cmd_entry.connect("activate", self.on_run_command)
        command.append(self.cmd_entry)
        self.btn_run = Gtk.Button()
        self._bind(self.btn_run, "set_label", "run")
        self.btn_run.connect("clicked", self.on_run_command)
        command.append(self.btn_run)
        page.append(command)
        self.pages.add_titled(page, "console", translate(self.language, "console"))

    def _build_settings(self):
        page = self._page_box()
        preferences = self._preferences_group(page, "launcher_preferences")
        self.language_combo = self._combo_row(
            preferences,
            "language_setting",
            [
                translate(self.language, "language_turkish"),
                translate(self.language, "language_english"),
            ],
            0,
        )
        self._bind(
            self.language_combo,
            "set_subtitle",
            "language_setting_description",
        )
        self.language_combo.connect("notify::selected", self._on_language_selected)

        self.appearance_combo = self._combo_row(
            preferences,
            "appearance_setting",
            [
                translate(self.language, "appearance_system"),
                translate(self.language, "appearance_dark"),
                translate(self.language, "appearance_light"),
            ],
            0,
        )
        self._bind(
            self.appearance_combo,
            "set_subtitle",
            "appearance_setting_description",
        )
        self.appearance_combo.connect(
            "notify::selected", self._on_appearance_selected
        )

        self.sandbox_mode_combo = self._combo_row(
            preferences,
            "sandbox_mode",
            [
                translate(self.language, "sandbox_mode_host"),
                translate(self.language, "sandbox_mode_rootfs"),
            ],
            SANDBOX_MODES.index(self.user_settings["sandbox_mode"]),
        )
        self._bind(
            self.sandbox_mode_combo,
            "set_subtitle",
            "sandbox_mode_description",
        )
        self.sandbox_mode_combo.connect(
            "notify::selected", self._on_launcher_mode_changed
        )

        self.desktop_environment_combo = self._combo_row(
            preferences,
            "desktop_environment",
            [
                translate(self.language, f"desktop_{environment}")
                for environment in DESKTOP_ENVIRONMENTS
            ],
            DESKTOP_ENVIRONMENTS.index(self.user_settings["desktop_environment"]),
        )
        self._bind(
            self.desktop_environment_combo,
            "set_subtitle",
            "desktop_environment_description",
        )
        self.desktop_environment_combo.connect(
            "notify::selected", self._on_launcher_mode_changed
        )

        self.profile_combo = self._combo_row(
            preferences,
            "security_profile",
            [
                translate(self.language, "security_profile_choose"),
                *[
                    translate(self.language, f"profile_{profile}")
                    for profile in SECURITY_PROFILES
                ],
            ],
            0,
        )
        self._bind(
            self.profile_combo,
            "set_subtitle",
            "security_profile_description",
        )
        self.profile_combo.connect("notify::selected", self._on_profile_selected)

        self.watchdog_switch = self.Adw.SwitchRow()
        self._bind(self.watchdog_switch, "set_title", "watchdog")
        self._bind(
            self.watchdog_switch,
            "set_subtitle",
            "watchdog_description",
        )
        self.watchdog_switch.set_active(self.watchdog_enabled)
        self.watchdog_switch.connect("notify::active", self._on_watchdog_changed)
        preferences.add(self.watchdog_switch)
        self._update_permission_availability()
        self._refresh_settings_choices()
        self.pages.add_titled(page, "settings", translate(self.language, "settings"))

    def _build_about(self):
        Gtk = self.Gtk
        page = self._page_box()
        heading = Gtk.Box(orientation=Gtk.Orientation.VERTICAL, spacing=12)
        heading.set_halign(Gtk.Align.CENTER)
        icon = Gtk.Image.new_from_icon_name("safebox")
        icon.set_pixel_size(64)
        heading.append(icon)
        title = Gtk.Label(label=f"SafeBox {self.version}")
        title.add_css_class("title-1")
        heading.append(title)
        description = Gtk.Label(xalign=0.5, wrap=True)
        self._bind(description, "set_text", "about_description")
        description.add_css_class("muted")
        heading.append(description)
        page.append(heading)

        details = self._preferences_group(page, "about")
        for title_key, value in (
            ("version", self.version),
            ("about_architecture", "Rust + Bubblewrap + GTK4/Libadwaita"),
            ("about_license", "MIT"),
            ("about_developer", "Mehmet Akif Şahin / winexee"),
        ):
            row = self.Adw.ActionRow()
            self._bind(row, "set_title", title_key)
            row.set_subtitle(value)
            details.add(row)

        repo_row = self.Adw.ActionRow()
        self._bind(repo_row, "set_title", "github_repository")
        repo_row.set_subtitle("https://github.com/winexee/safebox")
        link = Gtk.LinkButton.new_with_label(
            "https://github.com/winexee/safebox",
            translate(self.language, "open_github"),
        )
        self._bind(link, "set_label", "open_github")
        repo_row.add_suffix(link)
        details.add(repo_row)
        self.pages.add_titled(page, "about", translate(self.language, "about"))

    def _refresh_settings_choices(self):
        self._updating_settings = True
        try:
            language_selected = 0 if self.language == "tr" else 1
            if self.language_combo.get_selected() != language_selected:
                self.language_combo.set_selected(language_selected)
            appearance_model = self.Gtk.StringList.new(
                [
                    translate(self.language, "appearance_system"),
                    translate(self.language, "appearance_dark"),
                    translate(self.language, "appearance_light"),
                ]
            )
            self.appearance_combo.set_model(appearance_model)
            self.appearance_combo.set_selected(self._appearance_index)
            mode_model = self.Gtk.StringList.new(
                [
                    translate(self.language, "sandbox_mode_host"),
                    translate(self.language, "sandbox_mode_rootfs"),
                ]
            )
            self.sandbox_mode_combo.set_model(mode_model)
            self.sandbox_mode_combo.set_selected(
                SANDBOX_MODES.index(self.user_settings["sandbox_mode"])
            )
            desktop_model = self.Gtk.StringList.new(
                [
                    translate(self.language, f"desktop_{environment}")
                    for environment in DESKTOP_ENVIRONMENTS
                ]
            )
            self.desktop_environment_combo.set_model(desktop_model)
            self.desktop_environment_combo.set_selected(
                DESKTOP_ENVIRONMENTS.index(self.user_settings["desktop_environment"])
            )
            profile_model = self.Gtk.StringList.new(
                [
                    translate(self.language, "security_profile_choose"),
                    *[
                        translate(self.language, f"profile_{profile}")
                        for profile in SECURITY_PROFILES
                    ],
                ]
            )
            self.profile_combo.set_model(profile_model)
            self.profile_combo.set_selected(0)
        finally:
            self._updating_settings = False

    def _on_language_selected(self, row, _property):
        if self._updating_settings:
            return
        selected_language = "tr" if row.get_selected() == 0 else "en"
        if selected_language == self.language:
            return
        self.language = selected_language
        self._update_language()
        self._save_user_settings()

    def _on_appearance_selected(self, row, _property):
        if self._updating_settings:
            return
        self._appearance_index = row.get_selected()
        self._set_theme(self._appearance_index)
        self._save_user_settings()

    def _on_launcher_mode_changed(self, *_args):
        if self._updating_settings:
            return
        self._save_user_settings()
        self._update_permission_availability()
        self.refresh_status()

    def _on_profile_selected(self, row, _property):
        if self._updating_settings:
            return
        selected = row.get_selected()
        if selected <= 0 or selected > len(SECURITY_PROFILES):
            return
        profile = SECURITY_PROFILES[selected - 1]
        profile_values = security_profile_settings(profile)
        self._updating_settings = True
        try:
            self.sandbox_mode_combo.set_selected(
                SANDBOX_MODES.index(profile_values["sandbox_mode"])
            )
            self.chk_seccomp.set_active(profile_values["seccomp"])
            self.chk_net.set_active(profile_values["network"])
            self.chk_audio.set_active(profile_values["audio"])
            self.chk_share.set_active(profile_values["shared_folder"])
        finally:
            self._updating_settings = False
        self._update_permission_availability()
        self._save_user_settings()
        self.refresh_status()
        self.append_log(
            translate(
                self.language,
                "profile_applied",
                profile=translate(self.language, f"profile_{profile}"),
            )
        )
        self._updating_settings = True
        row.set_selected(0)
        self._updating_settings = False

    def _on_watchdog_changed(self, row, _property):
        if self._updating_settings:
            return
        self.watchdog_enabled = row.get_active()
        self._save_user_settings()
        self._advance_watchdog_state(self._status_data)
        self._update_status_labels()

    def _update_permission_availability(self):
        host_mode = self.sandbox_mode_combo.get_selected() == 0
        if host_mode and self.chk_share.get_active():
            self.chk_share.set_active(False)
        self.chk_share.set_sensitive(not host_mode)
        self.chk_share.set_subtitle(
            translate(
                self.language,
                "shared_folder_host_disabled"
                if host_mode
                else "shared_folder_description",
            )
        )

    def _set_theme(self, selected):
        scheme = (
            self.Adw.ColorScheme.DEFAULT,
            self.Adw.ColorScheme.FORCE_DARK,
            self.Adw.ColorScheme.FORCE_LIGHT,
        )[selected]
        self.Adw.StyleManager.get_default().set_color_scheme(scheme)

    def _on_resource_setting_changed(self, *_args):
        if not self._updating_settings:
            self._save_user_settings()

    def _save_user_settings(self):
        settings = {
            "language": self.language,
            "theme": ("system", "dark", "light")[self._appearance_index],
            "cpu_limit": int(self.cpu_combo.get_value()),
            "ram_limit": int(self._combo_value(self.ram_combo).split()[0]),
            "resolution": self._combo_value(self.res_combo),
            "sandbox_mode": SANDBOX_MODES[self.sandbox_mode_combo.get_selected()],
            "desktop_environment": DESKTOP_ENVIRONMENTS[
                self.desktop_environment_combo.get_selected()
            ],
            "watchdog_enabled": self.watchdog_enabled,
        }
        if not save_user_settings(settings):
            self.append_log(
                translate(self.language, "settings_save_failed"), is_error=True
            )
        else:
            self.user_settings = settings

    def _update_language(self):
        for widget, method, key in self.translatable:
            getattr(widget, method)(translate(self.language, key))
        self.window_title.set_title(translate(self.language, "app_title"))
        self.window_title.set_subtitle(translate(self.language, "subtitle"))
        self.navigation_button.set_label(translate(self.language, "navigation"))
        self.sidebar_page.set_title(translate(self.language, "navigation"))
        self.content_page.set_title(translate(self.language, "app_title"))
        for key in ("overview", "resources", "permissions", "console", "settings", "about"):
            child = self.pages.get_child_by_name(key)
            self.pages.get_page(child).set_title(translate(self.language, key))
        self._refresh_settings_choices()
        self._update_permission_availability()
        self._update_status_labels()
        self._update_resource_monitor(self._status_data)

    def _sync_theme_class(self, *_args):
        manager = self.Adw.StyleManager.get_default()
        if manager.get_dark():
            self.window.remove_css_class("light")
        else:
            self.window.add_css_class("light")
        self._update_error_tag_color()

    def _update_error_tag_color(self):
        if hasattr(self, "error_tag"):
            color = (
                "#ff7b63"
                if self.Adw.StyleManager.get_default().get_dark()
                else "#e01b24"
            )
            self.error_tag.set_property("foreground", color)

    def _on_navigation_selected(self, list_box, row):
        if row is not None:
            self.pages.set_visible_child_name(
                (
                    "overview",
                    "resources",
                    "permissions",
                    "console",
                    "settings",
                    "about",
                )[int(row.get_name())]
            )
            if self.split_view.get_collapsed():
                self.split_view.set_show_content(True)
                self.navigation_button.set_active(True)

    def _on_split_collapsed(self, split_view, _property):
        collapsed = split_view.get_collapsed()
        self.navigation_button.set_visible(collapsed)
        if collapsed:
            self.navigation_button.set_active(split_view.get_show_content())

    def _toggle_navigation_panel(self, button):
        if hasattr(self, "split_view") and self.split_view.get_collapsed():
            self.split_view.set_show_content(button.get_active())

    def _combo_value(self, row):
        model = row.get_model()
        return model.get_string(row.get_selected()) if row.get_selected() >= 0 else None

    def _update_status_labels(self):
        status = self._status_data
        running = bool(status.get("running"))
        unresponsive = bool(getattr(self, "_watchdog_unresponsive", False)) and running
        reason_key = getattr(self, "_watchdog_reason_key", None) or "status_unresponsive"
        self.status_badge.set_text(
            translate(
                self.language,
                reason_key
                if unresponsive
                else ("status_running" if running else "status_ready"),
            )
        )
        if unresponsive:
            self.status_badge.remove_css_class("status-pill")
            self.status_badge.add_css_class("warning-pill")
        else:
            self.status_badge.remove_css_class("warning-pill")
            self.status_badge.add_css_class("status-pill")
        rootfs_ready = status.get("rootfs_ok") is True
        host_mode = self.sandbox_mode_combo.get_selected() == 0
        host_mode_ready, _missing_tools = parse_host_mode_status(status)
        host_mode_ready = host_mode_ready is True
        self._log_status_diagnostic()
        if host_mode and host_mode_ready or not host_mode and rootfs_ready:
            self.rootfs_badge.remove_css_class("warning-pill")
            self.rootfs_badge.add_css_class("status-pill")
        else:
            self.rootfs_badge.remove_css_class("status-pill")
            self.rootfs_badge.add_css_class("warning-pill")
        self.rootfs_badge.set_text(
            translate(
                self.language,
                (
                    "host_mode_ready"
                    if host_mode_ready
                    else "host_mode_unavailable"
                )
                if host_mode
                else ("rootfs_ready" if rootfs_ready else "rootfs_missing"),
            )
        )
        busy = self._busy_starting or self._busy_installing or self._busy_stopping
        self.btn_stop.set_visible(running)
        self.btn_stop.set_sensitive(running and not self._busy_stopping)
        self.btn_stop.set_label(
            translate(
                self.language,
                "stopping_sandbox"
                if self._busy_stopping
                else ("recover_sandbox" if unresponsive else "stop_sandbox"),
            )
        )
        self.btn_install_rootfs.set_visible(not host_mode and not rootfs_ready)
        self.btn_install_rootfs.set_sensitive(
            not busy and not status.get("running") and not host_mode
        )
        self.btn_install_rootfs.set_label(
            translate(
                self.language,
                "installing_rootfs" if self._busy_installing else "install_rootfs",
            )
        )
        if self._busy_installing:
            self.btn_start.set_sensitive(False)
            self.btn_start.set_label(translate(self.language, "installing_rootfs"))
        elif status.get("running"):
            self.btn_start.set_sensitive(False)
            self.btn_start.set_label(translate(self.language, "status_running"))
        elif self._busy_starting:
            self.btn_start.set_sensitive(False)
            self.btn_start.set_label(translate(self.language, "starting"))
        elif self._busy_stopping:
            self.btn_start.set_sensitive(False)
            self.btn_start.set_label(translate(self.language, "stopping_sandbox"))
        elif (host_mode and not host_mode_ready) or (
            not host_mode and not rootfs_ready
        ):
            self.btn_start.set_sensitive(False)
            self.btn_start.set_label(translate(self.language, "start"))
        else:
            self.btn_start.set_sensitive(True)
            self.btn_start.set_label(translate(self.language, "start"))
        self.btn_import_file.set_sensitive(
            not busy
            and not running
            and ((host_mode and host_mode_ready) or (not host_mode and rootfs_ready))
        )

    def _update_resource_monitor(self, status):
        unavailable = translate(self.language, "resource_unavailable")
        if not status.get("running"):
            self.cpu_usage_value.set_text(unavailable)
            self.memory_usage_value.set_text(unavailable)
            self._last_cpu_sample = None
            return

        memory_text = format_memory_usage(status.get("memory_usage_bytes"))
        self.memory_usage_value.set_text(memory_text or unavailable)

        current_usec = status.get("cpu_usage_usec")
        now = time.monotonic()
        if type(current_usec) is not int:
            self.cpu_usage_value.set_text(unavailable)
            self._last_cpu_sample = None
            return
        if self._last_cpu_sample is None:
            self.cpu_usage_value.set_text(translate(self.language, "resource_sampling"))
        else:
            previous_usec, previous_time = self._last_cpu_sample
            percent = calculate_cpu_usage_percent(
                current_usec,
                previous_usec,
                now - previous_time,
                status.get("cpu_cores"),
            )
            self.cpu_usage_value.set_text(
                f"{percent:.1f}%" if percent is not None else unavailable
            )
        self._last_cpu_sample = (current_usec, now)

    def _stop_sandbox(self, *_args):
        if self._busy_stopping:
            return
        core_bin = resolve_bin("safebox-core")
        if not os.path.isfile(core_bin) or not os.access(core_bin, os.X_OK):
            self.append_log(translate(self.language, "core_binary_missing"), is_error=True)
            return
        self._busy_stopping = True
        self._update_status_labels()
        self.append_log(translate(self.language, "stopping_sandbox"))

        def stop_thread():
            try:
                result = subprocess.run(
                    [core_bin, "stop"],
                    capture_output=True,
                    text=True,
                    timeout=15,
                    check=False,
                )
                self.GLib.idle_add(
                    self._finish_stop_sandbox,
                    result.returncode,
                    result.stdout,
                    result.stderr,
                )
            except (OSError, subprocess.SubprocessError) as error:
                self.GLib.idle_add(
                    self._finish_stop_sandbox,
                    1,
                    "",
                    str(error),
                )

        threading.Thread(target=stop_thread, daemon=True).start()

    def _finish_stop_sandbox(self, exit_code, stdout, stderr):
        self._busy_stopping = False
        if exit_code == 0:
            message = (
                "sandbox_already_stopped"
                if "No active SafeBox session." in stdout
                else "sandbox_stopped"
            )
            self.append_log(translate(self.language, message))
        else:
            for line in stdout.splitlines():
                self.append_log(line)
            for line in stderr.splitlines():
                self.append_log(line, is_error=True)
            self.append_log(
                translate(
                    self.language,
                    "sandbox_stop_failed",
                    code=exit_code,
                    reason=stderr.strip() or stdout.strip() or "unknown error",
                ),
                is_error=True,
            )
        self.refresh_status()
        return False

    def _choose_import_file(self, *_args):
        if self._busy_starting or self._busy_installing or self._busy_stopping:
            return
        chooser = self.Gtk.FileChooserNative.new(
            translate(self.language, "import_file_title"),
            self.window,
            self.Gtk.FileChooserAction.OPEN,
            translate(self.language, "import_file_accept"),
            translate(self.language, "cancel"),
        )
        chooser.connect("response", self._on_import_file_response)
        self._import_file_dialog = chooser
        chooser.show()

    def _on_import_file_response(self, dialog, response):
        self._import_file_dialog = None
        if response != self.Gtk.ResponseType.ACCEPT:
            return
        selected = dialog.get_file()
        file_path = selected.get_path() if selected is not None else None
        ok, err_key, err_values = validate_import_file_candidate(
            file_path, running=bool(self._status_data.get("running"))
        )
        if not ok:
            self.append_log(
                translate(self.language, err_key, **err_values), is_error=True
            )
            return
        self.append_log(
            translate(
                self.language,
                "import_file_starting",
                name=os.path.basename(file_path),
            )
        )
        self.on_start_sandbox(None, file_path)

    def _advance_watchdog_state(self, status):
        prev_state = getattr(self, "_watchdog_state", "idle")
        prev_unresponsive = bool(getattr(self, "_watchdog_unresponsive", False))
        prev_strikes = getattr(self, "_watchdog_strikes", 0)
        enabled = getattr(self, "watchdog_enabled", True)
        state, strikes, unresponsive, reason_key = assess_watchdog_health(
            status, enabled=enabled, previous_strikes=prev_strikes
        )
        self._watchdog_state = state
        self._watchdog_strikes = strikes
        self._watchdog_unresponsive = unresponsive
        self._watchdog_reason_key = reason_key
        if not hasattr(self, "console_view"):
            return
        if unresponsive and (not prev_unresponsive or state != prev_state):
            detail = translate(self.language, reason_key or "status_unresponsive")
            self.append_log(
                translate(self.language, "watchdog_state_unresponsive", detail=detail),
                is_error=True,
            )
        elif prev_unresponsive and state == "healthy":
            self.append_log(translate(self.language, "watchdog_state_recovered"))

    def refresh_status(self):
        self._update_status_labels()
        if self._status_refresh_pending:
            return
        self._status_refresh_pending = True

        def refresh_thread():
            try:
                status, diagnostic = self._query_core_status_with_diagnostic()
            except Exception as error:
                status = None
                diagnostic = ("core_status_failed", {"reason": str(error)})
            self.GLib.idle_add(self._finish_status_refresh, status, diagnostic)

        threading.Thread(target=refresh_thread, daemon=True).start()

    def _finish_status_refresh(self, status, diagnostic):
        self._status_refresh_pending = False
        self._status_data = status or {}
        self._status_diagnostic = diagnostic
        self._advance_watchdog_state(self._status_data)
        self._update_status_labels()
        self._update_resource_monitor(self._status_data)
        return False

    def _poll_status(self):
        self.refresh_status()
        return True

    def _copy_log(self, button):
        start, end = self.console_view.get_buffer().get_bounds()
        self.Gdk.Display.get_default().get_clipboard().set_text(
            self.console_view.get_buffer().get_text(start, end, True)
        )
        self.append_log(translate(self.language, "copied"))

    def _clear_log(self, button):
        self.console_view.get_buffer().set_text("")
        self.append_log(translate(self.language, "log_cleared"))

    def _refresh_diagnostics(self, button):
        self.refresh_status()
        self.append_log(translate(self.language, "diagnostics_refreshed"))

    def append_log(self, text, is_error=False):
        buf = self.console_view.get_buffer()
        line = str(text)
        start_offset = buf.get_char_count()
        buf.insert(buf.get_end_iter(), line + "\n")
        if is_error_log_line(line, is_error):
            buf.apply_tag(
                self.error_tag,
                buf.get_iter_at_offset(start_offset),
                buf.get_end_iter(),
            )
        mark = buf.create_mark(None, buf.get_end_iter(), False)
        self.console_view.scroll_to_mark(mark, 0.05, True, 0.0, 1.0)

    def _log_status_diagnostic(self):
        diagnostic = self._status_diagnostic
        if (
            diagnostic == self._last_status_diagnostic
            and self.language == self._last_status_diagnostic_language
        ):
            return
        self._last_status_diagnostic = diagnostic
        self._last_status_diagnostic_language = self.language
        if diagnostic:
            key, values = diagnostic
            self.append_log(translate(self.language, key, **values), is_error=True)

    def query_core_status(self):
        """Query structured runtime and RootFS status from safebox-core status --json."""
        status, diagnostic = self._query_core_status_with_diagnostic()
        self._status_diagnostic = diagnostic
        return status

    def _query_core_status_with_diagnostic(self):
        core_bin = resolve_bin("safebox-core")
        if not os.path.isfile(core_bin) or not os.access(core_bin, os.X_OK):
            return None, ("core_binary_missing", {})
        try:
            res = subprocess.run(
                [core_bin, "status", "--json"],
                capture_output=True,
                text=True,
                timeout=2,
            )
        except subprocess.TimeoutExpired:
            return None, (
                "core_status_failed",
                {"reason": "status command timed out"},
            )
        except OSError as error:
            return None, ("core_status_failed", {"reason": str(error)})
        if res.returncode != 0:
            return None, (
                "core_status_failed",
                {"reason": f"exit code {res.returncode}: {res.stderr.strip()}"},
            )
        try:
            data = json.loads(res.stdout)
        except json.JSONDecodeError as error:
            return None, (
                "core_status_failed",
                {"reason": f"invalid JSON: {error}"},
            )
        if not isinstance(data, dict):
            return None, (
                "core_status_failed",
                {"reason": "status JSON is not an object"},
            )
        host_mode_ready, missing_tools = parse_host_mode_status(data)
        if host_mode_ready is None:
            diagnostic = ("core_status_outdated", {})
        elif not host_mode_ready:
            if missing_tools:
                diagnostic = (
                    "host_mode_requirements_missing",
                    {"requirements": ", ".join(missing_tools)},
                )
            else:
                diagnostic = ("host_mode_missing_unknown", {})
        else:
            diagnostic = None
        return data, diagnostic

    def _find_running_sandbox_pid(self, retries=1, status_out=None):
        bwrap_json = os.path.join(get_runtime_dir(), "safebox-bwrap.json")
        for attempt in range(retries):
            status_data = self.query_core_status()
            if status_data and status_data.get("running") and status_data.get("child_pid"):
                if isinstance(status_out, dict):
                    status_out.update(status_data)
                return str(status_data["child_pid"])
            try:
                with open(bwrap_json, "r", encoding="utf-8") as jf:
                    bwrap_info = json.load(jf)
                pid_candidate = str(bwrap_info.get("child-pid", "")).strip()
                if pid_candidate.isdigit() and pid_candidate != "0" and os.path.exists(f"/proc/{pid_candidate}"):
                    with open(f"/proc/{pid_candidate}/cgroup", "r", encoding="utf-8") as cgf:
                        if "safebox-app.scope" in cgf.read():
                            return pid_candidate
            except Exception:
                pass
            if attempt + 1 < retries:
                time.sleep(0.1)
        return None

    def on_run_command(self, widget):
        raw_cmd = self.cmd_entry.get_text().strip()
        self.cmd_entry.set_text("")
        if not raw_cmd:
            return

        cmd = raw_cmd.lower()
        self.append_log(f"> {raw_cmd}")

        # İzin verilen komutlar (whitelist)
        ALLOWED_DEV_CMDS = {"uname", "whoami", "pwd", "ls", "echo", "date"}

        if cmd == "help":
            self.append_log(f"SafeBox Sürüm: {self.version}")
            self.append_log("--- Kullanılabilir Komutlar ---")
            self.append_log("help      : Bu yardım menüsünü gösterir")
            self.append_log("status    : SafeBox durumunu gösterir")
            self.append_log("sysinfo   : Sistem bilgilerini gösterir")
            self.append_log("purge     : Önbelleği temizler")
            self.append_log("developer : Geliştirici modunu açar/kapatır")
            self.append_log("clear     : Konsol ekranını temizler")
        elif cmd == "clear":
            self.console_view.get_buffer().set_text("")
        elif cmd == "developer":
            self.dev_mode = not self.dev_mode
            st = "AÇIK" if self.dev_mode else "KAPALI"
            self.append_log(f"Geliştirici Modu: {st}")
            if self.dev_mode:
                self.append_log("Geliştirici komutları aktif. (test, test ultra ve sistem komutları: uname, vb.)")
        elif cmd == "status":
            status_data = {}
            pid = self._find_running_sandbox_pid(retries=1, status_out=status_data)
            if pid:
                extra = ""
                if status_data.get("running"):
                    disp = status_data.get("display") or "?"
                    ram = status_data.get("ram_gb") or "?"
                    cpu = status_data.get("cpu_cores") or "?"
                    seccomp_st = "Etkin" if status_data.get("seccomp") else "Kapalı"
                    net_st = "Paylaşımlı" if status_data.get("net") else "İzole"
                    extra = f"\nEkran: {disp} | RAM: {ram}GB | CPU: {cpu} | Ağ: {net_st} | Seccomp: {seccomp_st}"
                self.append_log(f"SafeBox Durumu: Çalışıyor (PID: {pid})\nMasaüstü: Cinnamon 2D{extra}")
            else:
                self.append_log("SafeBox Durumu: Hazır (Çalışan oturum yok)\nMasaüstü: Cinnamon 2D")
        elif cmd == "sysinfo":
            status_data = self.query_core_status()
            rootfs_state = "Hazır" if (status_data and status_data.get("rootfs_ok")) else "Bilinmiyor/Eksik"
            self.append_log(f"SafeBox Sürüm: {self.version}\nÇekirdek: Rust (safebox-core)\nMasaüstü: Cinnamon 2D\nRootFS: {rootfs_state}")
        elif cmd == "purge":
            if self._find_running_sandbox_pid(retries=1):
                self.append_log("[UYARI] SafeBox aktifken önbellek temizlenemez. Önce oturumu kapatın.")
                return
            try:
                targets = glob.glob(os.path.expanduser("~/.local/share/safebox/mock_*"))
                for target in targets:
                    if os.path.isdir(target):
                        shutil.rmtree(target)
                    else:
                        os.remove(target)
                self.append_log(f"Önbellek temizlendi. Öğeler: {len(targets)}")
            except Exception as e:
                self.append_log(f"[HATA] Purge başarısız: {e}")
        elif cmd in ("test", "test ultra"):
            if not self.dev_mode:
                self.append_log("Bu komutu kullanabilmek için Geliştirici Modu (developer) aktif olmalıdır.")
                return

            is_ultra = (cmd == "test ultra")
            ram_text = self._combo_value(self.ram_combo) or "4 GB"
            cpu_text = str(int(self.cpu_combo.get_value()))
            expected_ram_gb = int(ram_text.split()[0])
            expected_cpu_cores = int(cpu_text.split()[0])
            net_shared = self.chk_net.get_active()
            seccomp_enabled = self.chk_seccomp.get_active()

            self.cmd_entry.set_sensitive(False)
            self.btn_run.set_sensitive(False)
            self.append_log("[🔍 SİSTEM TESTİ BAŞLANIYOR]")

            threading.Thread(
                target=self._run_diagnostics_thread,
                args=(is_ultra, expected_ram_gb, expected_cpu_cores, net_shared, seccomp_enabled),
                daemon=True,
            ).start()
        else:
            if self.dev_mode:
                try:
                    cmd_parts = shlex.split(raw_cmd)
                except ValueError as e:
                    self.append_log(f"[HATA] Geçersiz komut sözdizimi: {e}")
                    return

                base_cmd = cmd_parts[0] if cmd_parts else ""
                if base_cmd not in ALLOWED_DEV_CMDS:
                    self.append_log(f"[HATA] '{base_cmd}' komutuna izin yok!")
                    self.append_log(f"İzin verilen sistem komutları: {', '.join(sorted(ALLOWED_DEV_CMDS))}")
                    return

                try:
                    res = subprocess.run(cmd_parts, capture_output=True, text=True, timeout=5)
                    if res.stdout:
                        self.append_log(res.stdout.strip())
                    if res.stderr:
                        self.append_log(f"[STDERR] {res.stderr.strip()}")
                    if res.returncode != 0:
                        self.append_log(f"[UYARI] Çıkış kodu: {res.returncode}")
                except Exception as e:
                    self.append_log(f"[HATA] {e}")
            else:
                self.append_log("Geçersiz komut. Komutları görmek için 'help' yazın.")

    def _run_diagnostics_thread(self, is_ultra, expected_ram_gb, expected_cpu_cores, net_shared, seccomp_enabled=True):
        def log(msg):
            GLib.idle_add(self.append_log, msg)

        def reenable_console():
            self.cmd_entry.set_sensitive(True)
            self.btn_run.set_sensitive(True)

        tests_passed = 0
        tests_total = 0
        tests_unknown = 0
        errors = []

        try:
            # Test 1: RootFS kontrolü
            tests_total += 1
            status_data = self.query_core_status()
            rootfs_path = (
                status_data.get("rootfs_path")
                if isinstance(status_data, dict)
                else None
            ) or "/var/lib/safebox/rootfs"
            rootfs_ok = (
                status_data.get("rootfs_ok") is True
                if isinstance(status_data, dict)
                else (
                    os.path.isfile(os.path.join(rootfs_path, ".safebox-rootfs-complete"))
                    and os.path.isfile(os.path.join(rootfs_path, "usr/bin/cinnamon"))
                    and os.path.isfile(os.path.join(rootfs_path, "usr/bin/nemo"))
                )
            )
            if rootfs_ok:
                log("✓ RootFS: Tam ve eksiksiz kurulu.")
                tests_passed += 1
            else:
                msg = "✗ RootFS: Eksik veya hatalı kurulum (sudo safebox-setup gerekli)"
                log(msg)
                errors.append(msg)

            # Test 2: SafeBox-Core Çalışıyor mu?
            tests_total += 1
            try:
                current_user = getpass.getuser()
                status_data = {}
                sandbox_pid = self._find_running_sandbox_pid(retries=10, status_out=status_data)

                if sandbox_pid:
                    if status_data.get("running"):
                        if isinstance(status_data.get("ram_gb"), int):
                            expected_ram_gb = status_data["ram_gb"]
                        if isinstance(status_data.get("cpu_cores"), int):
                            expected_cpu_cores = status_data["cpu_cores"]
                        if isinstance(status_data.get("net"), bool):
                            net_shared = status_data["net"]
                        if isinstance(status_data.get("seccomp"), bool):
                            seccomp_enabled = status_data["seccomp"]
                        log(
                            f"✓ Arka Plan Süreci: Aktif (PID: {sandbox_pid}, "
                            f"Ekran: {status_data.get('display') or '?'}, "
                            f"RAM: {expected_ram_gb}GB, CPU: {expected_cpu_cores})"
                        )
                    else:
                        log(f"✓ Arka Plan Süreci: Aktif (PID: {sandbox_pid})")
                    tests_passed += 1

                    # Test 3: Cgroup Limiti
                    tests_total += 1
                    try:
                        with open(f"/proc/{sandbox_pid}/cgroup", "r", encoding="utf-8") as cgf:
                            cgroup_path = cgf.read()

                        if "safebox-app.scope" in cgroup_path:
                            log("✓ Kaynak Sınırları: Süreç izole edilmiş Cgroup içinde.")
                            tests_passed += 1

                            if is_ultra:
                                tests_total += 2
                                try:
                                    cgroup_lines = [line.strip() for line in cgroup_path.splitlines() if line.strip()]
                                    v2_lines = [line for line in cgroup_lines if line.startswith("0::")]
                                    if v2_lines:
                                        real_cgroup = "/sys/fs/cgroup" + v2_lines[0][3:]
                                    else:
                                        real_cgroup = "/sys/fs/cgroup/unified" + cgroup_lines[0].split(":", 2)[-1]

                                    with open(f"{real_cgroup}/memory.max", "r", encoding="utf-8") as mf:
                                        actual_mem = mf.read().strip()

                                    with open(f"{real_cgroup}/cpu.max", "r", encoding="utf-8") as cf:
                                        actual_cpu = cf.read().strip().split()[0]

                                    expected_ram = str(expected_ram_gb * 1024**3)
                                    host_cores = _allowed_cpu_count()
                                    capped_cores = min(expected_cpu_cores, host_cores)
                                    expected_cpu = str(capped_cores * 100000)

                                    if actual_mem == expected_ram or (actual_mem == "max" and expected_ram == "0"):
                                        log(f"  ✓ Cgroup RAM: Seçilen değer uygulandı (memory.max={actual_mem})")
                                        tests_passed += 1
                                    else:
                                        log(f"  ✗ Cgroup RAM: HATALI! Beklenen: {expected_ram}, Uygulanan: {actual_mem}")
                                        errors.append("Cgroup RAM limiti hatalı.")

                                    if actual_cpu == expected_cpu or (actual_cpu == "max" and expected_cpu == "0"):
                                        log(f"  ✓ Cgroup CPU: Seçilen değer uygulandı (cpu.max={actual_cpu})")
                                        tests_passed += 1
                                    else:
                                        log(f"  ✗ Cgroup CPU: HATALI! Beklenen: {expected_cpu}, Uygulanan: {actual_cpu}")
                                        errors.append("Cgroup CPU limiti hatalı.")

                                except Exception as e:
                                    log(f"  ⚠ Cgroup Limitleri doğrulanamadı: {e}")
                                    tests_unknown += 2
                                    errors.append("Cgroup doğrulama hatası.")

                                tests_total += 1
                                try:
                                    with open(f"/proc/{sandbox_pid}/status", "r", encoding="utf-8") as sf:
                                        status_lines = sf.readlines()
                                    cpus_allowed = [
                                        line.split(":")[1].strip()
                                        for line in status_lines
                                        if line.startswith("Cpus_allowed_list")
                                    ]
                                    if cpus_allowed:
                                        host_cores = _allowed_cpu_count()
                                        capped_cores = min(expected_cpu_cores, host_cores)
                                        actual_cpu_count = _cpu_list_count(cpus_allowed[0])
                                        if actual_cpu_count == capped_cores:
                                            log(f"  ✓ CPU Affinity: {actual_cpu_count} çekirdek sınırı doğrulandı ({cpus_allowed[0]})")
                                            tests_passed += 1
                                        else:
                                            log(f"  ✗ CPU Affinity: Beklenen {capped_cores} çekirdek, bulunan {actual_cpu_count} ({cpus_allowed[0]})")
                                            errors.append(f"CPU Affinity yanlış: Beklenen {capped_cores} çekirdek, bulunan {actual_cpu_count}")
                                    else:
                                        log("  ⚠ CPU Affinity: Cpus_allowed_list bulunamadı.")
                                        tests_unknown += 1
                                except Exception as e:
                                    log(f"  ⚠ CPU Affinity okunamadı: {e}")
                                    tests_unknown += 1
                        else:
                            msg = f"✗ Kaynak Sınırları: Süreç varsayılan Cgroup'ta! ({cgroup_path.strip()})"
                            log(msg)
                            errors.append(msg)
                    except Exception as e:
                        msg = f"⚠ Kaynak Sınırları: Cgroup doğrulanamadı ({e})"
                        log(msg)
                        errors.append(msg)
                        tests_unknown += 1

                    # Namespace ve Filesystem Testleri (Sadece Ultra)
                    if is_ultra:
                        # 1. Namespaces
                        for ns, name in [("mnt", "Mount"), ("pid", "PID"), ("uts", "UTS"), ("ipc", "IPC"), ("user", "USER"), ("net", "Network")]:
                            tests_total += 1
                            try:
                                h = os.readlink(f"/proc/self/ns/{ns}")
                                g_proc = subprocess.run(["readlink", f"/proc/{sandbox_pid}/ns/{ns}"], capture_output=True, text=True, timeout=2)
                                g = g_proc.stdout.strip() if g_proc.returncode == 0 else ""

                                if not g:
                                    log(f"  ⚠ {name} Namespace: Okunamadı!")
                                    tests_unknown += 1
                                    errors.append(f"{name} Namespace okunamadı.")
                                    continue

                                if ns == "net" and net_shared:
                                    log(f"  ✓ {name} Namespace: PASS - Ağ bilerek paylaşıldı (NET=1).")
                                    tests_passed += 1
                                elif h != g:
                                    log(f"  ✓ {name} Namespace: İzole (Guest: {g.split(':')[-1][:-1]})")
                                    tests_passed += 1
                                else:
                                    suffix = " (KAPALI OLMASINA RAĞMEN)" if ns == "net" else ""
                                    log(f"  ✗ {name} Namespace: HOST İLE PAYLAŞILMIŞ!{suffix}")
                                    errors.append(f"{name} Namespace izole edilmemiş!")
                            except Exception as e:
                                log(f"  ⚠ {name} Namespace: Kontrol Hatası! ({e})")
                                tests_unknown += 1
                                errors.append(f"{name} Namespace hata: {e}")

                        # 2. Filesystem Mountinfo (RootFS ve sızıntı kontrolü)
                        tests_total += 1
                        try:
                            with open(f"/proc/{sandbox_pid}/mountinfo", "r", encoding="utf-8") as mf:
                                mountinfo = mf.read()

                            leaks = [f"/home/{current_user}", "/root", "/mnt", "/media"]
                            leak_found = False
                            for line in mountinfo.splitlines():
                                parts = line.split()
                                if len(parts) >= 5:
                                    root_path = parts[3]
                                    mount_point = parts[4]
                                    for leak in leaks:
                                        if root_path in (leak, f"{leak}/") or mount_point in (leak, f"{leak}/"):
                                            leak_found = True
                                            log(f"  ✗ Mountinfo: Host {leak} dizini SIZMIŞ! ({root_path} -> {mount_point})")
                                            errors.append(f"Host {leak} sızıntısı!")

                            if not leak_found:
                                log("  ✓ Mountinfo: Host özel dizinleri (/home, /root, vb.) izole.")
                                tests_passed += 1
                        except Exception as e:
                            log(f"  ⚠ Mountinfo İzolasyon: Kontrol edilemedi ({e})")
                            tests_unknown += 1
                            errors.append(f"Mountinfo testi hata: {e}")

                        tests_total += 1
                        try:
                            with open(f"/proc/{sandbox_pid}/mountinfo", "r", encoding="utf-8") as mf:
                                mounts = mf.readlines()

                            root_mounts = [m.split() for m in mounts if len(m.split()) >= 5 and m.split()[4] == "/"]
                            if root_mounts and rootfs_path in root_mounts[0][3]:
                                log("  ✓ RootFS Mount: Root (/) mount tablosu doğrulandı.")
                                tests_passed += 1
                            else:
                                log("  ✗ RootFS Mount: Hatalı izolasyon veya sızıntı var!")
                                errors.append("Root mount izolasyonu başarısız.")
                        except Exception as e:
                            log(f"  ⚠ RootFS Mount: Kontrol edilemedi ({e})")
                            tests_unknown += 1
                            errors.append(f"Root mount testi hata: {e}")

                        # 3. Gerçek Dosya Erişimi (Host /home ve Cihaz sızıntı testi)
                        tests_total += 1
                        try:
                            home_access = subprocess.run(
                                ["nsenter", "-m", "-U", "-t", str(sandbox_pid), "ls", f"/home/{current_user}"],
                                capture_output=True,
                                text=True,
                                timeout=3,
                            )
                            if "nsenter:" in home_access.stderr:
                                log(f"  ⚠ Filesystem /home: nsenter çalıştırılamadı ({home_access.stderr.strip()})")
                                tests_unknown += 1
                            elif home_access.returncode != 0:
                                log(f"  ✓ Filesystem: Guest içinden /home/{current_user} erişilemez durumda.")
                                tests_passed += 1
                            else:
                                log(f"  ✗ Filesystem: Guest içinden /home/{current_user} okunabiliyor!")
                                errors.append("Gerçek /home erişim sızıntısı!")
                        except Exception as e:
                            log(f"  ⚠ Filesystem /home: Gerçek erişim testi yapılamadı ({e})")
                            tests_unknown += 1

                        tests_total += 1
                        try:
                            dev_proc = subprocess.run(
                                ["nsenter", "-m", "-U", "-t", str(sandbox_pid), "ls", "/dev"],
                                capture_output=True,
                                text=True,
                                timeout=3,
                            )
                            if dev_proc.returncode != 0:
                                log(f"  ⚠ Filesystem /dev: okunamadı ({dev_proc.stderr.strip()})")
                                tests_unknown += 1
                            else:
                                dev_access = dev_proc.stdout
                                host_devs = []
                                for bd in glob.glob("/sys/block/*"):
                                    bd_name = os.path.basename(bd)
                                    if not bd_name.startswith("loop") and not bd_name.startswith("ram"):
                                        host_devs.append(bd_name)
                                if os.path.exists("/dev/dri"):
                                    host_devs.append("dri")

                                dev_leak = any(hd in dev_access.split() for hd in host_devs)
                                if dev_leak:
                                    log("  ✗ Filesystem: /dev altında host donanımları (disk/gpu) okunabiliyor!")
                                    errors.append("/dev gerçek erişim izolasyonu başarısız!")
                                else:
                                    log("  ✓ Filesystem: /dev izole; host disk/gpu cihazları görünmüyor.")
                                    tests_passed += 1
                        except Exception as e:
                            log(f"  ⚠ Filesystem /dev: Gerçek erişim testi yapılamadı ({e})")
                            tests_unknown += 1

                        # 4. Hostname
                        tests_total += 1
                        try:
                            host_proc = subprocess.run(
                                ["nsenter", "-m", "-u", "-U", "-t", str(sandbox_pid), "cat", "/proc/sys/kernel/hostname"],
                                capture_output=True,
                                text=True,
                                timeout=3,
                            )
                            if host_proc.returncode != 0:
                                log(f"  ⚠ UTS: Hostname okunamadı ({host_proc.stderr.strip()})")
                                tests_unknown += 1
                            else:
                                hostname_check = host_proc.stdout.strip()
                                if hostname_check == "safebox-sandbox":
                                    log("  ✓ UTS: Hostname 'safebox-sandbox' olarak doğrulandı.")
                                    tests_passed += 1
                                else:
                                    log(f"  ✗ UTS: Hostname sızıntısı! Beklenen: safebox-sandbox, Bulunan: '{hostname_check}'")
                                    errors.append(f"Hostname sızıntısı: {hostname_check}")
                        except Exception as e:
                            log(f"  ⚠ UTS: Hostname kontrol edilemedi ({e})")
                            tests_unknown += 1

                        # 5. Seccomp BPF & NoNewPrivs
                        tests_total += 2
                        try:
                            with open(f"/proc/{sandbox_pid}/status", "r", encoding="utf-8") as sf:
                                status_map = {}
                                for line in sf:
                                    if ":" in line:
                                        k, v = line.split(":", 1)
                                        status_map[k.strip()] = v.strip()

                            no_new_privs = status_map.get("NoNewPrivs")
                            if no_new_privs == "1":
                                log("  ✓ Güvenlik Bayrağı: NoNewPrivs=1 etkin.")
                                tests_passed += 1
                            else:
                                log(f"  ✗ Güvenlik Bayrağı: NoNewPrivs beklenmedik değer ({no_new_privs})")
                                errors.append(f"NoNewPrivs={no_new_privs}")

                            seccomp_mode = status_map.get("Seccomp")
                            if not seccomp_enabled:
                                log(f"  ✓ Seccomp BPF: PASS - Kullanıcı tercihiyle devre dışı (Seccomp={seccomp_mode}).")
                                tests_passed += 1
                            elif seccomp_mode == "2":
                                log("  ✓ Seccomp BPF: Filtre etkin (Seccomp=2 / FILTER).")
                                tests_passed += 1
                            else:
                                log(f"  ✗ Seccomp BPF: Filtre etkin değil! (Seccomp={seccomp_mode})")
                                errors.append(f"Seccomp etkin değil (Seccomp={seccomp_mode})")
                        except Exception as e:
                            log(f"  ⚠ Seccomp / NoNewPrivs doğrulanamadı ({e})")
                            tests_unknown += 2
                else:
                    log("✗ Sandbox Runtime: FAIL (Çalışan bir oturum yok)")
                    errors.append("Sandbox başlatılamadı.")
                    if is_ultra:
                        log("  ⚠ Cgroup: UNKNOWN")
                        log("  ⚠ Namespace: UNKNOWN")
                        log("  ⚠ Filesystem: UNKNOWN")
                        log("  ⚠ Hostname: UNKNOWN")
                        log("  ⚠ Seccomp / NoNewPrivs: UNKNOWN")
                        tests_total += 17
                        tests_unknown += 17
            except Exception as e:
                msg = f"✗ Arka Plan Kontrolü hatası: {e}"
                log(msg)
                errors.append(msg)
                tests_unknown += 1

            # Sonuç
            if tests_total > 0:
                tests_failed = tests_total - tests_passed - tests_unknown
                log(f"\n[SONUÇ] PASS: {tests_passed} | FAIL: {tests_failed} | UNKNOWN: {tests_unknown} (Toplam: {tests_total} Test)")
                if is_ultra and errors:
                    log("--- Ultra Detaylı Hata Listesi ---")
                    for err in errors:
                        log(err)
                    log("----------------------------------")
            else:
                log("\n[SONUÇ] Test yapılamadı.")

        finally:
            GLib.idle_add(reenable_console)

    def on_start_sandbox(self, widget, import_file=None):
        if self._busy_starting or self._busy_installing or self._busy_stopping:
            return
        ram_text = self._combo_value(self.ram_combo)
        cpu_text = str(int(self.cpu_combo.get_value()))
        res = self._combo_value(self.res_combo)
        if not ram_text or not cpu_text or not res:
            self.append_log("[HATA] Lütfen RAM, CPU ve çözünürlük seçin.")
            return

        ram = ram_text.split()[0]
        cpu = cpu_text.split()[0]
        net = "1" if self.chk_net.get_active() else "0"
        audio = "1" if self.chk_audio.get_active() else "0"
        share = "1" if self.chk_share.get_active() else "0"
        seccomp = "1" if self.chk_seccomp.get_active() else "0"

        self.btn_start.set_sensitive(False)
        self.btn_import_file.set_sensitive(False)
        self._busy_starting = True
        self.btn_start.set_label(translate(self.language, "starting"))
        self.append_log(f"[BAŞLATILIYOR] RAM={ram}GB, CPU={cpu}, Ekran={res}, Seccomp={seccomp}...")
        sandbox_mode = SANDBOX_MODES[self.sandbox_mode_combo.get_selected()]
        desktop_environment = DESKTOP_ENVIRONMENTS[
            self.desktop_environment_combo.get_selected()
        ]

        def run_thread():
            engine_path = resolve_bin("safebox-core")
            cmd = [
                engine_path,
                "--mode",
                sandbox_mode,
                "--desktop",
                desktop_environment,
                ram,
                cpu,
                res,
                share,
                audio,
                net,
                seccomp,
            ]
            if import_file:
                cmd.extend(["--import-file", import_file])

            def forward_output(stream, is_error):
                if stream is None:
                    return
                for line in stream:
                    self.GLib.idle_add(
                        self.append_log, line.rstrip("\r\n"), is_error
                    )

            try:
                proc = subprocess.Popen(
                    cmd,
                    stdout=subprocess.PIPE,
                    stderr=subprocess.PIPE,
                    text=True,
                    encoding="utf-8",
                    errors="replace",
                    bufsize=1,
                )
                readers = [
                    threading.Thread(
                        target=forward_output,
                        args=(proc.stdout, False),
                        daemon=True,
                    ),
                    threading.Thread(
                        target=forward_output,
                        args=(proc.stderr, True),
                        daemon=True,
                    ),
                ]
                for reader in readers:
                    reader.start()
                rc = proc.wait()
                for reader in readers:
                    reader.join()
            except OSError as error:
                self.GLib.idle_add(
                    self.append_log,
                    f"[HATA] Engine başlatılamadı: {error}",
                    True,
                )
                rc = 1
            self.GLib.idle_add(self.on_sandbox_finished, rc)

        threading.Thread(target=run_thread, daemon=True).start()

    def on_sandbox_finished(self, returncode):
        if returncode == 0:
            self._busy_starting = False
            self.btn_start.set_sensitive(True)
            self.btn_start.set_label(translate(self.language, "start"))
            self.append_log("[KAPANDI] Sanal alan sonlandırıldı.")
            self.refresh_status()
            return

        if returncode == 106:
            self._busy_starting = False
            self.btn_start.set_sensitive(True)
            self.btn_start.set_label(translate(self.language, "start"))
            self.append_log("[UYARI] SafeBox zaten çalışıyor. Aynı anda birden fazla oturum açılamaz.")
            self.refresh_status()
            return

        if returncode == 105:
            self.append_log("[HATA] RootFS eksik. Kurulum gerekiyor.")
            dialog = self.Adw.MessageDialog.new(
                self.window,
                translate(self.language, "rootfs_dialog_title"),
                translate(self.language, "rootfs_dialog_body"),
            )
            dialog.add_response("cancel", translate(self.language, "cancel"))
            dialog.add_response("setup", translate(self.language, "install"))
            dialog.set_response_appearance("setup", self.Adw.ResponseAppearance.SUGGESTED)
            dialog.set_default_response("setup")
            dialog.set_close_response("cancel")
            dialog.connect("response", self._on_rootfs_dialog_response)
            dialog.present()
            return

        self.btn_start.set_sensitive(True)
        self._busy_starting = False
        self.btn_start.set_label(translate(self.language, "start"))
        self.refresh_status()
        self.append_log(f"[HATA] Beklenmeyen kapanış (Hata kodu: {returncode})")

        # Hata detaylarını yalnızca son oturum logundan çıkar
        log_path = os.path.expanduser("~/.local/share/safebox/safebox-engine.log")
        if os.path.exists(log_path):
            try:
                with open(log_path, "r", encoding="utf-8") as f:
                    lines = f.readlines()
                last_session_idx = 0
                for idx, line in enumerate(lines):
                    if line.startswith("=== ["):
                        last_session_idx = idx
                recent_lines = lines[last_session_idx:]
                error_lines = [
                    line.strip()
                    for line in recent_lines
                    if "bwrap:" in line or "failed to exec" in line or "[HATA]" in line
                ]
                if error_lines:
                    self.append_log("--- Hata Detayı ---")
                    for el in error_lines[-3:]:
                        self.append_log(el, is_error=True)
                    self.append_log("-------------------")
            except Exception:
                pass

    def _on_rootfs_dialog_response(self, dialog, response):
        if response != "setup":
            self._busy_starting = False
            self.refresh_status()
            return
        self._busy_starting = False
        self._start_rootfs_install()

    def _start_rootfs_install(self, *_args):
        if self._busy_installing:
            return
        if not shutil.which("pkexec"):
            self.append_log(
                translate(
                    self.language,
                    "rootfs_install_unavailable",
                    code=127,
                    error="pkexec not found",
                ),
                is_error=True,
            )
            self.refresh_status()
            return
        if not shutil.which("safebox-setup"):
            self.append_log(
                translate(
                    self.language,
                    "rootfs_install_unavailable",
                    code=127,
                    error="safebox-setup not found",
                ),
                is_error=True,
            )
            self.refresh_status()
            return

        self._busy_installing = True
        self.btn_start.set_sensitive(False)
        self.btn_start.set_label(translate(self.language, "installing_rootfs"))
        self.btn_install_rootfs.set_sensitive(False)
        self.btn_install_rootfs.set_label(translate(self.language, "installing_rootfs"))
        self.append_log(translate(self.language, "rootfs_install_started"))
        self.nav_list.select_row(self.nav_rows[3])

        def setup_thread():
            try:
                process = subprocess.Popen(
                    ["pkexec", "safebox-setup", "--yes"],
                    stdout=subprocess.PIPE,
                    stderr=subprocess.STDOUT,
                    text=True,
                    encoding="utf-8",
                    errors="replace",
                    bufsize=1,
                )
                if process.stdout is not None:
                    for line in process.stdout:
                        self.GLib.idle_add(self.append_log, line.rstrip("\r\n"))
                returncode = process.wait()
            except OSError as error:
                self.GLib.idle_add(
                    self.append_log,
                    translate(
                        self.language,
                        "rootfs_install_unavailable",
                        code=127,
                        error=str(error),
                    ),
                )
                returncode = 127
            self.GLib.idle_add(self._finish_rootfs_install, returncode)

        threading.Thread(target=setup_thread, daemon=True).start()

    def _finish_rootfs_install(self, returncode):
        self._busy_installing = False
        key = "rootfs_install_success" if returncode == 0 else "rootfs_install_failure"
        self.append_log(
            translate(self.language, key, code=returncode),
            is_error=returncode != 0,
        )
        self.refresh_status()


def main():
    global _GTK, GLib
    import gi

    gi.require_version("Gtk", "4.0")
    gi.require_version("Adw", "1")
    gi.require_version("Gdk", "4.0")
    from gi.repository import Adw, Gdk, GLib, Gtk

    _GTK = (Gtk, Adw, GLib, Gdk)
    app = Adw.Application(application_id="com.winexe.safebox")
    app.connect("activate", lambda application: SafeBoxGUI(application).window.present())
    return app.run(None)


if __name__ == "__main__":
    main()
