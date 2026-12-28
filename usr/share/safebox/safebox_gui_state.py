"""Display-independent configuration and localization helpers for SafeBox."""

import gzip
import json
import multiprocessing
import os
import re
import shutil
import stat
import subprocess
import tempfile
import threading
from dataclasses import dataclass


RAM_LIMITS = (1, 2, 3, 4, 6, 8)
RESOLUTIONS = (
    "800x600",
    "1024x576",
    "1024x768",
    "1280x720",
    "1366x768",
    "1600x900",
    "1920x1080",
)
XEPHYR_FRAME_WIDTH_MARGIN = 86
XEPHYR_FRAME_HEIGHT_MARGIN = 69
SANDBOX_MODES = ("host", "rootfs")
DESKTOP_ENVIRONMENTS = ("xfce",)
HOST_DESKTOP_BINARIES = {
    "xfce": ("startxfce4", "xfce4-session"),
}
SECURITY_PROFILES = ("strict", "balanced", "dev")
CLIPBOARD_MODES = ("off", "host_to_guest", "guest_to_host", "bidirectional")
MAX_CLIPBOARD_TEXT_BYTES = 256 * 1024
CLIPBOARD_SIZE_LIMITS = (64 * 1024, 256 * 1024, 1024 * 1024)
PIDS_LIMIT_OPTIONS = (512, 1536, 2048)
DEFAULT_PIDS_MAX = 1536
WATCHDOG_STALE_SECONDS = 15
WATCHDOG_DESKTOP_STALE_SECONDS = 20
WATCHDOG_STRIKE_THRESHOLD = 2
ACTIVE_POLL_INTERVAL_SECONDS = 2
IDLE_POLL_INTERVAL_SECONDS = 10
MIN_CPU_SAMPLE_WINDOW_SECONDS = 0.75
MAX_IMPORT_FILE_BYTES = 256 * 1024 * 1024
FALLBACK_APP_VERSION = "2.7.3"


@dataclass(frozen=True)
class PermissionDefaults:
    seccomp: bool = True
    strict_seccomp: bool = False
    network: bool = False
    audio: bool = False
    shared_folder: bool = False
    hardware_acceleration: bool = False
    experimental_writable_rootfs: bool = False
    experimental_sudo: bool = False
    clipboard_mode: str = "off"
    clipboard_max_bytes: int = MAX_CLIPBOARD_TEXT_BYTES
    pids_max: int = DEFAULT_PIDS_MAX
    disable_swap: bool = True
    identity_mask: bool = False
    quarantine_export: bool = False
    landlock: bool = False
    non_dumpable: bool = False


DEFAULT_PERMISSIONS = PermissionDefaults()

TRANSLATIONS = {
    "en": {
        "app_title": "SafeBox",
        "subtitle": "A private, isolated desktop for safer exploration",
        "overview": "Overview",
        "resources": "Resources & Display",
        "permissions": "Permissions & Sharing",
        "console": "Console & Diagnostics",
        "settings": "Settings",
        "about": "About",
        "version": "Version",
        "status_ready": "Ready",
        "status_running": "Running",
        "status_unresponsive": "Sandbox unresponsive",
        "status_xephyr_dead": "Display offline (Xephyr ended)",
        "status_desktop_unresponsive": "Desktop session unresponsive",
        "status_degraded": "Sandbox partially stopped",
        "rootfs_ready": "RootFS ready",
        "rootfs_missing": "RootFS not ready",
        "hero_description": "A disposable desktop isolated from your personal files.",
        "start": "Start",
        "stop": "Stop",
        "starting": "Starting sandbox…",
        "profile_required_title": "Select a security profile",
        "profile_required_body": "Please select a security profile first (Permissions & Sharing → Security Profile) before starting the sandbox.",
        "profile_required_log": "[WARNING] Please select a security profile first before starting the sandbox.",
        "import_file": "Import File into Sandbox",
        "import_file_description": "Copies a single regular file (up to 256 MiB) read-only into ~/Imported and starts a session.",
        "import_file_title": "Choose a file to import",
        "import_file_accept": "Import",
        "import_file_local_error": "Select a file stored on this device.",
        "import_file_invalid_error": "Only existing regular files can be imported into SafeBox.",
        "import_file_too_large": "{name} exceeds the 256 MiB import size limit.",
        "import_file_running_error": "Stop the active sandbox session before importing another file.",
        "import_file_importing": "Importing file…",
        "import_file_starting": "Copying {name} into a private, read-only sandbox mount and starting a session.",
        "status_importing": "Preparing import…",
        "watchdog_state_unresponsive": "Watchdog alert: {detail}. Use Recover / Force Stop if needed.",
        "watchdog_state_recovered": "Watchdog: sandbox session is healthy again.",
        "stop_sandbox": "Stop Sandbox",
        "stopping_sandbox": "Stopping sandbox…",
        "sandbox_stopped": "Sandbox stopped.",
        "sandbox_already_stopped": "No active sandbox was running.",
        "sandbox_stop_failed": "Could not stop sandbox (exit code {code}): {reason}",
        "recover_sandbox": "Recover / Force Stop",
        "watchdog": "Unresponsive session watchdog",
        "watchdog_description": "Detects a stalled SafeBox engine heartbeat and offers recovery.",
        "security_profile": "Security profile",
        "security_profile_description": "Applies a starting preset on Isolated RootFS (XFCE); you can adjust any toggle afterward. Permissions are never saved.",
        "security_profile_custom_hint": "Custom permission overrides are active for this session; select a profile to reset.",
        "profile_strict": "Strict (Isolated RootFS)",
        "profile_balanced": "Balanced (Network + Audio)",
        "profile_dev": "Flexible (Network + Audio + OverlayFS)",
        "profile_custom": "Custom",
        "active_profile_badge": "Profile: {profile}",
        "active_profile_strict": "Strict",
        "active_profile_balanced": "Balanced",
        "active_profile_dev": "Flexible",
        "active_profile_custom": "Custom",
        "active_profile_none": "Not selected",
        "profile_applied": "Applied the {profile} profile. Permission choices are session-only.",
        "sandbox_mode": "Sandbox mode",
        "sandbox_mode_description": "Choose read-only host mode or a separate RootFS.",
        "sandbox_mode_host_detail": "0 MB setup, read-only host apps (/usr/share/applications), /home isolated. If XFCE is not installed on the host, a lightweight dark Openbox + tint2 session opens.",
        "sandbox_mode_rootfs_detail": "Separate Debian/Ubuntu RootFS, optional sharing.",
        "sandbox_mode_host": "Host (Fast Read-Only)",
        "sandbox_mode_rootfs": "Isolated RootFS",
        "desktop_environment": "Desktop environment",
        "desktop_environment_description": "Choose a session available inside the selected sandbox.",
        "desktop_auto": "Auto (Lightest)",
        "desktop_openbox": "Openbox",
        "desktop_icewm": "IceWM",
        "desktop_xfce": "XFCE",
        "desktop_host_missing_hint": "{desktop} is not installed on this host — Instant Host will fall back to Openbox + tint2 and show host apps read-only.",
        "desktop_host_installed_hint": "{desktop} is installed on this host and ready for Instant Host mode (host apps remain visible read-only).",
        "host_mode_overview_fallback_notice": "Instant Host (Balanced): {desktop} is not installed on the host, so a lightweight dark Openbox + tint2 session will open with host applications (/usr/share/applications) mounted read-only.",
        "host_mode_overview_notice": "Instant Host mode: {desktop} will open using host applications (/usr/share/applications) mounted read-only; personal /home files stay isolated.",
        "host_mode_ready": "Instant Host ready",
        "host_mode_unavailable": "Instant Host unavailable",
        "core_binary_missing": "safebox-core binary not found in PATH, the source build, or /usr/bin.",
        "core_status_failed": "Could not read safebox-core status: {reason}",
        "core_status_outdated": "safebox-core status JSON has no valid host_mode_ok field; update or rebuild safebox-core.",
        "host_mode_requirements_missing": "Instant Host unavailable: missing {requirements}.",
        "host_mode_missing_unknown": "Instant Host is unavailable, but safebox-core did not report the missing requirements.",
        "install_rootfs": "Install RootFS",
        "installing_rootfs": "Installing RootFS…",
        "rootfs_install_started": "RootFS setup started. Progress is shown in Console & Diagnostics.",
        "rootfs_install_success": "RootFS setup completed successfully (exit code: {code}).",
        "rootfs_install_failure": "RootFS setup failed (exit code: {code}).",
        "rootfs_install_unavailable": "Could not start RootFS setup (exit code: {code}): {error}",
        "settings_save_failed": "Could not save launcher settings.",
        "security_summary": "Security at a glance",
        "privacy": "Personal privacy",
        "privacy_description": "Your home files stay outside the sandbox.",
        "isolation": "Isolated desktop",
        "isolation_description": "Runs in a separate user and process namespace.",
        "ephemeral": "Ephemeral RAM",
        "ephemeral_description": "RAM is volatile; sandbox changes are discarded when the session ends.",
        "gpu": "GPU acceleration",
        "gpu_description": "Hardware GPU access stays disabled for isolation.",
        "readonly": "Read-only system",
        "readonly_description": "The host system files are not writable from the sandbox.",
        "resource_settings": "Resource limits",
        "cpu": "CPU limit (cores)",
        "memory": "Memory limit",
        "memory_description": "RAM limit (cgroup MemoryMax), not disk space. /home/safebox uses temporary tmpfs memory and resets on exit.",
        "memory_high_warning": "RAM limit, not disk space (/home/safebox is temporary tmpfs). Warning: {selected} GB is close to host RAM ({total} GB) and may slow down your system.",
        "live_monitor": "Live resource monitor",
        "cpu_usage": "Sandbox CPU usage",
        "memory_usage": "Sandbox memory usage",
        "resource_sampling": "Sampling…",
        "resource_unavailable": "Unavailable",
        "resource_cgroup_unavailable": "Cgroup v2 unavailable",
        "cgroup_telemetry_error": "Live resource telemetry unavailable (cgroup v2): {reason}",
        "resolution": "Screen resolution",
        "resolution_workarea_hint": "{requested} is larger than the usable screen area and will start as {actual}. Hide the dock/panel or enlarge the window area for full size.",
        "display_settings": "Display",
        "hardware_acceleration": "Hardware acceleration",
        "hardware_acceleration_description": "GPU device passthrough is unavailable by design.",
        "permission_settings": "Sandbox permissions",
        "network": "Network access",
        "network_description": "Shares the host network (and abstract Unix sockets). Off keeps network isolated.",
        "audio": "Audio access",
        "audio_description": "Shares the host audio socket and may expose microphone access.",
        "shared_folder": "Writable shared folder",
        "shared_folder_description": "Mounts ~/SafeBox-Paylasim as a read/write folder.",
        "shared_folder_host_disabled": "This restriction applies only in Host (Fast Read-Only) mode; use Isolated RootFS for all options.",
        "clipboard_sharing": "Clipboard sharing",
        "clipboard_mode_off": "Off",
        "clipboard_mode_host_to_guest": "Host to Sandbox",
        "clipboard_mode_guest_to_host": "Sandbox to Host",
        "clipboard_mode_bidirectional": "Bidirectional",
        "clipboard_description_off": "Text-only clipboard bridge is off; host and sandbox clipboards stay isolated.",
        "clipboard_description_host_to_guest": "Copies plain text one-way from host to sandbox only (no drag-and-drop).",
        "clipboard_description_risky": "Warning: Sandbox can write to the host clipboard (password/token leak and clipboard command-injection risk; text-only).",
        "clipboard_tool_missing": "[WARNING] Clipboard sharing unavailable: install xclip or xsel on the host (e.g. sudo apt install xclip).",
        "clipboard_bridge_started": "[INFO] Text clipboard bridge active (Mode: {mode}, Tool: {tool}, Display: {display}).",
        "clipboard_bridge_stopped": "[INFO] Text clipboard bridge stopped.",
        "file_transfer_group": "One-time file import",
        "seccomp": "Seccomp system-call filter",
        "seccomp_description": "Blocks high-risk kernel and namespace system calls.",
        "seccomp_disabled_warning": "Warning: syscall filtering is disabled; kernel attack surface is significantly larger.",
        "reduced_protection": "Reduced defense",
        "security_impact": "Security impact",
        "high_impact": "Expands access",
        "logs": "Session log",
        "copy": "Copy",
        "clear": "Clear",
        "refresh": "Refresh diagnostics",
        "command": "Command",
        "command_placeholder": "Enter a command (type help for commands)",
        "run": "Run",
        "language": "Language",
        "navigation": "Sections",
        "theme": "Appearance",
        "theme_dark": "Dark",
        "theme_light": "Light",
        "theme_system": "System",
        "language_setting": "Language",
        "language_setting_description": "Choose the language used throughout SafeBox.",
        "appearance_setting": "Appearance",
        "appearance_setting_description": "Choose the launcher color scheme.",
        "launcher_preferences": "Launcher preferences",
        "experimental_features": "Experimental Features",
        "experimental_writable_rootfs": "Temporary writable system layer (OverlayFS)",
        "experimental_writable_rootfs_description": "Allows modifying system files during the session; all changes are discarded on exit. The host kernel is shared; use a full VM (QEMU/KVM) for real malware analysis.",
        "experimental_writable_rootfs_host_disabled": "This restriction applies only in Host (Fast Read-Only) mode; use Isolated RootFS for all options. The host kernel is shared; use a full VM (QEMU/KVM) for real malware analysis.",
        "experimental_sudo": "sudo / Elevated privileges (Experimental)",
        "experimental_sudo_description": "Runs Isolated RootFS as container root (uid=0) with sudo support (enable Temporary writable system layer / OverlayFS for /etc, /usr, /var or apt). Uses a Multi-UID user namespace (newuidmap/newgidmap with /etc/subuid and /etc/subgid) for real chown/apt/sudo -u when available, and automatically falls back to a single-UID wrapper otherwise. Does NOT grant real host root privileges; the host kernel is shared, so use a full VM (QEMU/KVM) for real malware analysis.",
        "experimental_sudo_host_disabled": "This restriction applies only in Host (Fast Read-Only) mode; use Isolated RootFS for all options. The host kernel is shared; use a full VM (QEMU/KVM) for real malware analysis.",
        "experimental_badge": "Experimental",
        "language_turkish": "Türkçe",
        "language_english": "English",
        "appearance_system": "System",
        "appearance_dark": "Dark",
        "appearance_light": "Light",
        "about_description": "A private, isolated desktop for safer exploration.",
        "about_architecture": "Architecture",
        "about_license": "License",
        "about_developer": "Developer",
        "github_repository": "GitHub repository",
        "open_github": "Open repository",
        "about_version_updates_group": "Version & Updates",
        "update_check_btn": "Check for Updates",
        "update_apply_btn": "Update",
        "update_installing_btn": "Updating…",
        "update_status_checking": "Checking…",
        "update_status_up_to_date": "Up to date",
        "update_status_outdated": "Update available",
        "update_status_outdated_latest": "Update available (Latest: {latest})",
        "update_status_offline": "Offline",
        "update_status_check_failed": "Check failed",
        "update_confirm_title": "Update SafeBox to v{latest}?",
        "update_confirm_deb": "Detected Debian/Pardus/Ubuntu package installation ({target}).\n\nSafeBox will download {asset} and SHA256SUMS.txt from the official GitHub release, verify the SHA-256 checksum, and run pkexec apt install -y.",
        "update_confirm_git": "Detected Git source repository ({path}).\n\nSafeBox will check for uncommitted changes, run git pull --ff-only, and rebuild with cargo build --release --workspace --locked.",
        "update_confirm_proceed": "Update Now",
        "update_info_title": "Manual Update Guidance",
        "update_info_snap": "SafeBox is running inside a Snap package.\n\nRun the following command in a terminal to update:\nsnap refresh safebox",
        "update_info_other": "Automatic package installation is not supported for this setup ({detail}).\n\nOpen the official GitHub Releases page to download v{latest}?",
        "update_open_releases_btn": "Open Releases",
        "update_result_ok_title": "Update completed",
        "update_result_ok_body": "Update completed. Restart SafeBox for the changes to take effect.",
        "update_result_err_title": "Update could not be completed",
        "update_err_dirty_git": "Local uncommitted changes were found in {path}. Commit or stash your changes before updating.",
        "update_err_git_pull": "git pull --ff-only failed: {detail}",
        "update_err_cargo_missing": "cargo was not found in PATH or ~/.cargo/bin. Install Rust or download a prebuilt release package from GitHub Releases.",
        "update_err_cargo_build": "cargo build --release --workspace --locked failed: {detail}",
        "update_err_release_fetch": "Could not retrieve release assets from GitHub: {detail}",
        "update_err_asset_missing": "Required release file ({name}) was not found in the v{latest} release.",
        "update_err_url_untrusted": "Rejected untrusted download URL outside official GitHub Releases: {url}",
        "update_err_download": "Failed to download {name}: {detail}",
        "update_err_checksum_missing": "SHA256SUMS.txt does not contain an entry for {name}. Installation aborted.",
        "update_err_checksum_mismatch": "SHA-256 checksum verification failed for {name}. Installation aborted.",
        "update_err_pkexec_missing": "pkexec is not installed on this system. Install policykit-1 / pkexec or run sudo apt install manually.",
        "update_err_pkexec_cancelled": "Administrator authorization was cancelled or denied (exit code {code}).",
        "update_err_apt_lock": "APT/dpkg database is locked by another package manager. Close other update tools and try again.\n\n{detail}",
        "update_err_apt_failed": "Package installation failed (exit code {code}):\n{detail}",
        "copied": "Log copied to clipboard.",
        "log_cleared": "Log cleared.",
        "diagnostics_refreshed": "Diagnostics refreshed.",
        "rootfs_dialog_title": "SafeBox RootFS is missing",
        "rootfs_dialog_body": "The sandbox needs its base filesystem. Start the setup now? Administrator authorization may be required.",
        "install": "Set up",
        "cancel": "Cancel",
        "sandbox_ready_log": "SafeBox is ready (version: {version}).",
        "console_help_hint": "Type 'help' to see available commands.",
        "console_help_text": "SafeBox Version: {version}\n--- Available Commands ---\nhelp      : Show this help menu\nstatus    : Show SafeBox status\nsysinfo   : Show system details\npurge     : Clear cached mock directories\ndeveloper : Toggle developer mode\nclear     : Clear console output",
        "developer_mode_state": "Developer Mode: {state}",
        "developer_cmds_hint": "Developer commands active (test, test ultra, and tools: uname, etc.).",
        "developer_mode_required": "Developer Mode ('developer') must be active to run this command.",
        "diagnostics_starting": "[STARTING SYSTEM DIAGNOSTICS]",
        "console_status_running": "SafeBox Status: Running (PID: {pid})\nDesktop: {desktop}",
        "console_status_running_details": "\nDisplay: {display} | RAM: {ram} | CPU: {cpu} | Network: {net} | Seccomp: {seccomp}",
        "console_status_idle": "SafeBox Status: Ready (No active session)\nDesktop: {desktop}",
        "console_net_shared": "Shared",
        "console_net_isolated": "Isolated",
        "console_seccomp_enabled": "Enabled",
        "console_seccomp_disabled": "Disabled",
        "console_sysinfo": "SafeBox Version: {version}\nCore: Rust (safebox-core)\nMode: {mode}\nDesktop: {desktop}\nRootFS: {rootfs}",
        "console_rootfs_ready": "Ready",
        "console_rootfs_missing": "Missing/Uninstalled",
        "state_on": "ON",
        "state_off": "OFF",
        "unknown_error": "unknown error",
        "console_purge_active": "[WARN] Cannot clear cache while SafeBox is active. Stop the session first.",
        "console_purge_done": "Cache cleared. Removed items: {count}",
        "console_purge_failed": "[ERROR] Purge failed: {error}",
        "console_syntax_error": "[ERROR] Invalid command syntax: {error}",
        "console_cmd_denied": "[ERROR] Command '{cmd}' is not allowed!",
        "console_cmd_allowed": "Allowed system commands: {allowed}",
        "console_exit_warning": "[WARN] Exit code: {code}",
        "console_invalid_command": "Invalid command. Type 'help' to see available commands.",
        "start_select_resources": "[ERROR] Please select RAM, CPU, and resolution.",
        "start_launching_log": "[STARTING] Mode={mode}, Desktop={desktop}, RAM={ram}, CPU={cpu}, Display={res}, Seccomp={seccomp}...",
        "resolution_adjusted": "Screen workarea limited the sandbox display from {requested} to {actual}.",
        "engine_launch_failed": "[ERROR] Could not start safebox-core: {error}",
        "sandbox_closed_log": "[CLOSED] Sandbox session terminated.",
        "sandbox_stopped_by_user_log": "[INFO] Sandbox stopped by user.",
        "sandbox_already_running_log": "[WARN] SafeBox is already running. Concurrent sessions are not allowed.",
        "sandbox_rootfs_missing_log": "[ERROR] RootFS is missing. Setup is required.",
        "sandbox_squashfs_mount_failed_log": "[ERROR] Bundled RootFS image could not be mounted or extracted (SquashFS/FUSE error).",
        "sandbox_cgroup_failed_log": "[ERROR] Sandbox could not start because cgroup v2 / systemd-run resource limits could not be enforced (exit code: 107). Verify systemd --user and cgroup v2 availability.",
        "sandbox_unexpected_exit_log": "[ERROR] Unexpected sandbox exit (exit code: {code})",
        "sandbox_error_details_header": "--- Error Details ---",
        "sandbox_error_dialog_title": "SafeBox could not start",
        "sandbox_error_dialog_body": "The sandbox exited unexpectedly (exit code: {code}).\n\n{detail}",
        "sandbox_error_dialog_no_detail": "Check the session log for more details.",
        "sandbox_error_dialog_log_read_failed": "Could not read the engine log: {error}",
        "close": "Close",
        "pids_limit": "Maximum concurrent apps and tasks",
        "pids_limit_description": "Prevents a single app from spawning hundreds of copies and freezing your computer.",
        "pids_limit_512": "512 (Strict)",
        "pids_limit_1536": "1536 (Default)",
        "pids_limit_2048": "2048 (Flexible)",
        "disable_swap": "Do not use disk swap",
        "disable_swap_description": "Stops the sandbox from writing overflow memory to your computer's disk and slowing it down.",
        "pids_usage": "Sandbox running tasks",
        "strict_seccomp": "Block local network connections too",
        "strict_seccomp_description": "When network is off, also stops apps inside from opening even local (localhost) connections. Can stay off for daily use.",
        "strict_seccomp_net_note": "Not applied while network access is enabled.",
        "landlock_sudo_disabled": "Not applied while experimental sudo is enabled.",
        "share_quarantine_overlap_note": "Note: While the writable shared folder is active, it bypasses the quarantine export boundary.",
        "cpu_description": "Maximum processor cores the sandbox can use (1–{max_cpu}).",
        "cpu_limit_clamped_max": "Adjusted to system maximum ({max_val} cores).",
        "cpu_limit_clamped_min": "Adjusted to minimum allowed value ({min_val} core).",
        "cpu_limit_invalid": "Enter a valid number between {min_val} and {max_val}.",
        "memory_mb_description": "RAM limit in MB (system total: {total} MB). /home/safebox and /tmp are in-memory tmpfs mounts (~{tmpfs_gib} GiB kernel 50% RAM cap, capped by cgroup RAM) and reset on exit.",
        "memory_mb_high_warning": "Warning: {selected} MB leaves little headroom (available: ~{avail} MB / total: {total} MB) and may slow down your computer. /home/safebox tmpfs shows ~{tmpfs_gib} GiB (50% RAM).",
        "memory_limit_clamped_max": "Adjusted to system RAM maximum ({max_val} MB).",
        "memory_limit_clamped_min": "Adjusted to minimum allowed value ({min_val} MB).",
        "memory_limit_invalid": "Enter a valid number between {min_val} and {max_val} MB.",
        "fullscreen_enter": "Fullscreen (F11)",
        "fullscreen_exit": "Exit Fullscreen (F11 / Esc)",
        "start_fullscreen": "Start fullscreen",
        "start_fullscreen_description": "Opens the sandbox desktop in fullscreen mode. To leave, close the window or press Ctrl+Shift to release input grab and switch windows.",
        "clipboard_size_limit": "Clipboard size limit",
        "clipboard_size_limit_description": "Maximum plain-text payload transferred per clipboard sync.",
        "clipboard_size_64k": "64 KiB",
        "clipboard_size_256k": "256 KiB (Default)",
        "clipboard_size_1m": "1 MiB",
        "identity_mask": "Hide computer name and time zone",
        "identity_mask_description": "Assigns a random computer name on each launch, sets the clock to UTC and language to English to reduce tracking.",
        "quarantine_export": "Safe file export folder",
        "quarantine_export_description": "Moves only regular files out to ~/SafeBox-Karantina when you close the session and prevents them from running as programs.",
        "landlock_lsm": "Extra file access lock",
        "landlock_lsm_description": "Restricts apps inside to only allowed folders. Automatically skipped if unsupported by your system or when experimental sudo is on.",
        "non_dumpable": "Extra startup memory protection",
        "non_dumpable_description": "Adds extra memory protection during the startup wrapper step. Standard runtime protection is already enabled automatically.",
        "watchdog_event_pids_max": "[WATCHDOG] Cgroup PID limit hit (+{delta}, total: {total}) — fork/process creation blocked.",
        "watchdog_event_mem_high": "[WATCHDOG] Cgroup memory high threshold hit (+{delta}, total: {total}).",
        "watchdog_event_mem_max": "[WATCHDOG] Cgroup memory limit reached (+{delta}, total: {total}).",
        "watchdog_event_mem_oom": "[WATCHDOG] Cgroup OOM event detected (+{delta}, total: {total}).",
        "watchdog_event_mem_oom_kill": "[WATCHDOG] Cgroup OOM killer terminated a sandbox process (+{delta}, total: {total}).",
        "watchdog_event_clip_truncated": "[WATCHDOG] Clipboard text ({direction}) exceeded limit ({original} B > {limit} B) and was truncated.",
        "watchdog_event_clip_sanitized": "[WATCHDOG] Stripped {removed} unsafe control/ANSI/BiDi characters from sandbox clipboard text.",
    },
    "tr": {
        "app_title": "SafeBox",
        "subtitle": "Güvenli keşif için özel ve yalıtılmış masaüstü",
        "overview": "Genel Bakış",
        "resources": "Kaynak ve Ekran",
        "permissions": "İzinler ve Paylaşım",
        "console": "Konsol ve Tanılama",
        "settings": "Ayarlar",
        "about": "Hakkında",
        "version": "Sürüm",
        "status_ready": "Hazır",
        "status_running": "Çalışıyor",
        "status_unresponsive": "Sanal alan yanıt vermiyor",
        "status_xephyr_dead": "Ekran kapandı (Xephyr sonlandı)",
        "status_desktop_unresponsive": "Masaüstü oturumu yanıt vermiyor",
        "status_degraded": "Sanal alan kısmen durdu",
        "rootfs_ready": "RootFS hazır",
        "rootfs_missing": "RootFS hazır değil",
        "hero_description": "Kişisel dosyalarınızdan yalıtılmış, geçici bir masaüstü.",
        "start": "Başlat",
        "stop": "Durdur",
        "starting": "Sanal alan başlatılıyor…",
        "profile_required_title": "Güvenlik profili seçin",
        "profile_required_body": "Lütfen önce bir güvenlik profili seçin (İzinler ve Paylaşım → Güvenlik Profili).",
        "profile_required_log": "[UYARI] Lütfen önce bir güvenlik profili seçin.",
        "import_file": "Dosyayı Sanal Alana Aktar",
        "import_file_description": "Tek bir normal dosyayı (en fazla 256 MiB) ~/Imported altına salt okunur aktarır ve oturumu başlatır.",
        "import_file_title": "Aktarılacak dosyayı seçin",
        "import_file_accept": "Aktar",
        "import_file_local_error": "Bu cihazda kayıtlı bir dosya seçin.",
        "import_file_invalid_error": "SafeBox içine yalnızca mevcut normal dosyalar aktarılabilir.",
        "import_file_too_large": "{name} dosyası 256 MiB içe aktarma sınırını aşıyor.",
        "import_file_running_error": "Başka bir dosya aktarmadan önce etkin sanal alan oturumunu durdurun.",
        "import_file_importing": "Dosya aktarılıyor…",
        "import_file_starting": "{name} özel, salt okunur sanal alan bağlamasına kopyalanıyor ve oturum başlatılıyor.",
        "status_importing": "İçe aktarma hazırlanıyor…",
        "watchdog_state_unresponsive": "Watchdog uyarısı: {detail}. Gerekirse Kurtar / Zorla Durdur kullanın.",
        "watchdog_state_recovered": "Watchdog: sanal alan oturumu yeniden sağlıklı.",
        "stop_sandbox": "Sanal Alanı Durdur",
        "stopping_sandbox": "Sanal alan durduruluyor…",
        "sandbox_stopped": "Sanal alan durduruldu.",
        "sandbox_already_stopped": "Çalışan bir sanal alan yoktu.",
        "sandbox_stop_failed": "Sanal alan durdurulamadı (çıkış kodu {code}): {reason}",
        "recover_sandbox": "Kurtar / Zorla Durdur",
        "watchdog": "Yanıtsız oturum izleyicisi",
        "watchdog_description": "SafeBox motorunun takılı kalan kalp atışını algılar ve kurtarma seçeneği sunar.",
        "security_profile": "Güvenlik profili",
        "security_profile_description": "Tam İzole RootFS (XFCE) üzerinde çalışan başlangıç şablonu uygular; ardından izinleri dilediğiniz gibi değiştirebilirsiniz. İzinler kaydedilmez.",
        "security_profile_custom_hint": "Bu oturumda özel izin değişiklikleri etkin; sıfırlamak için bir profil seçin.",
        "profile_strict": "Sıkı (Tam İzole RootFS)",
        "profile_balanced": "Dengeli (Ağ + Ses)",
        "profile_dev": "Esnek (Ağ + Ses + OverlayFS)",
        "profile_custom": "Özel",
        "active_profile_badge": "Profil: {profile}",
        "active_profile_strict": "Sıkı",
        "active_profile_balanced": "Dengeli",
        "active_profile_dev": "Esnek",
        "active_profile_custom": "Özel",
        "active_profile_none": "Seçilmedi",
        "profile_applied": "{profile} profili uygulandı. İzin tercihleri yalnızca bu oturum içindir.",
        "sandbox_mode": "Sanal alan modu",
        "sandbox_mode_description": "Salt okunur ana sistem veya ayrı RootFS seçin.",
        "sandbox_mode_host_detail": "0 MB kurulum, ana sistem uygulamaları (/usr/share/applications) salt-okunur görünür, /home izole. Ana sistemde XFCE kurulu değilse hafif koyu temalı Openbox + tint2 oturumu açılır.",
        "sandbox_mode_rootfs_detail": "Ayrı Debian/Ubuntu RootFS, isteğe bağlı paylaşım.",
        "sandbox_mode_host": "Ana Sistem (Hızlı Salt-Okunur)",
        "sandbox_mode_rootfs": "Tam İzole RootFS",
        "desktop_environment": "Masaüstü ortamı",
        "desktop_environment_description": "Seçili sanal alanda kullanılabilir oturumu seçin.",
        "desktop_auto": "Otomatik (En Hafif)",
        "desktop_openbox": "Openbox",
        "desktop_icewm": "IceWM",
        "desktop_xfce": "XFCE",
        "desktop_host_missing_hint": "{desktop} bu bilgisayarda kurulu değil — Openbox + tint2 yedek oturumu açılır ve ana sistem uygulamaları salt-okunur görünür.",
        "desktop_host_installed_hint": "{desktop} bu bilgisayarda kurulu ve Anında Başlat modu için hazır (ana sistem uygulamaları salt-okunur görünür).",
        "host_mode_overview_fallback_notice": "Anında Ana Sistem (Dengeli): Ana sistemde {desktop} kurulu olmadığı için hafif koyu temalı Openbox + tint2 oturumu açılır; ana sistem uygulamaları (/usr/share/applications) salt-okunur görünür.",
        "host_mode_overview_notice": "Anında Ana Sistem modu: {desktop} oturumunda ana sistem uygulamaları (/usr/share/applications) salt-okunur görünür; kişisel /home dosyalarınız izole kalır.",
        "host_mode_ready": "Anında Ana Sistem hazır",
        "host_mode_unavailable": "Anında Ana Sistem kullanılamıyor",
        "core_binary_missing": "safebox-core ikilisi PATH, kaynak derlemesi veya /usr/bin içinde bulunamadı.",
        "core_status_failed": "safebox-core durumu okunamadı: {reason}",
        "core_status_outdated": "safebox-core durum JSON'unda geçerli host_mode_ok alanı yok; safebox-core'u güncelleyin veya yeniden derleyin.",
        "host_mode_requirements_missing": "Anında Ana Sistem kullanılamıyor: eksik gereksinimler {requirements}.",
        "host_mode_missing_unknown": "Anında Ana Sistem kullanılamıyor; safebox-core eksik gereksinimleri bildirmedi.",
        "install_rootfs": "RootFS Kur",
        "installing_rootfs": "RootFS kuruluyor…",
        "rootfs_install_started": "RootFS kurulumu başladı. İlerleme Konsol ve Tanılama bölümünde gösteriliyor.",
        "rootfs_install_success": "RootFS kurulumu başarıyla tamamlandı (çıkış kodu: {code}).",
        "rootfs_install_failure": "RootFS kurulumu başarısız oldu (çıkış kodu: {code}).",
        "rootfs_install_unavailable": "RootFS kurulumu başlatılamadı (çıkış kodu: {code}): {error}",
        "settings_save_failed": "Başlatıcı ayarları kaydedilemedi.",
        "security_summary": "Güvenlik özeti",
        "privacy": "Kişisel gizlilik",
        "privacy_description": "Ev dizininiz sanal alanın dışında kalır.",
        "isolation": "Yalıtılmış masaüstü",
        "isolation_description": "Ayrı kullanıcı ve süreç ad alanında çalışır.",
        "ephemeral": "Geçici bellek (RAM)",
        "ephemeral_description": "RAM uçucudur; oturum sona erince sanal alan değişiklikleri silinir.",
        "gpu": "GPU hızlandırması",
        "gpu_description": "Yalıtım için donanım GPU erişimi kapalıdır.",
        "readonly": "Salt okunur sistem",
        "readonly_description": "Ana sistem dosyaları sanal alandan yazılamaz.",
        "resource_settings": "Kaynak sınırları",
        "cpu": "CPU sınırı (çekirdek)",
        "memory": "Bellek sınırı",
        "memory_description": "Disk değil RAM sınırıdır (cgroup MemoryMax). /home/safebox geçici tmpfs bellekte tutulur ve oturum kapanınca sıfırlanır.",
        "memory_high_warning": "Disk değil RAM sınırıdır (/home/safebox geçici tmpfs). Uyarı: {selected} GB, ana makine RAM'ine ({total} GB) yakındır; sistemi yavaşlatabilir.",
        "live_monitor": "Canlı kaynak izleyici",
        "cpu_usage": "Sanal alan CPU kullanımı",
        "memory_usage": "Sanal alan bellek kullanımı",
        "resource_sampling": "Ölçülüyor…",
        "resource_unavailable": "Kullanılamıyor",
        "resource_cgroup_unavailable": "Cgroup v2 kullanılamıyor",
        "cgroup_telemetry_error": "Canlı kaynak izleme kullanılamıyor (cgroup v2): {reason}",
        "resolution": "Ekran çözünürlüğü",
        "resolution_workarea_hint": "{requested} kullanılabilir ekran alanından büyük; {actual} olarak başlatılacak. Tam boyut için dock/paneli gizleyin veya pencere alanını büyütün.",
        "display_settings": "Ekran",
        "hardware_acceleration": "Donanım hızlandırması",
        "hardware_acceleration_description": "GPU aygıtı aktarımı tasarım gereği kullanılamaz.",
        "permission_settings": "Sanal alan izinleri",
        "network": "Ağ erişimi",
        "network_description": "Ana sistem ağını (ve soyut Unix soketlerini) paylaşır. Kapalıyken ağ yalıtılır.",
        "audio": "Ses erişimi",
        "audio_description": "Ana sistem ses soketini paylaşır ve mikrofon erişimi açabilir.",
        "shared_folder": "Yazılabilir paylaşılan klasör",
        "shared_folder_description": "~/SafeBox-Paylasim dizinini okuma/yazma ile bağlar.",
        "shared_folder_host_disabled": "Bu kısıt yalnızca Ana Sistem (Host RO) modunda geçerlidir; tüm seçenekler için Tam İzole RootFS kullanın.",
        "clipboard_sharing": "Pano paylaşımı",
        "clipboard_mode_off": "Kapalı",
        "clipboard_mode_host_to_guest": "Bilgisayardan Sanal Alana",
        "clipboard_mode_guest_to_host": "Sanal Alandan Bilgisayara",
        "clipboard_mode_bidirectional": "Çift Taraflı",
        "clipboard_description_off": "Yalnızca metin pano köprüsü kapalıdır; ana sistem ve sanal alan panoları ayrı kalır.",
        "clipboard_description_host_to_guest": "Yalnızca düz metin ana bilgisayardan sanal alana tek yönlü aktarılır (sürükle-bırak yok).",
        "clipboard_description_risky": "Uyarı: Sanal alan ana sistem panosuna yazabilir; şifre/token sızıntısı ve pano üzerinden komut riski taşır (yalnızca metin).",
        "clipboard_tool_missing": "[UYARI] Pano paylaşımı başlatılamadı: ana sistemde xclip veya xsel bulunamadı (ör. sudo apt install xclip).",
        "clipboard_bridge_started": "[BİLGİ] Metin pano köprüsü etkin (Mod: {mode}, Araç: {tool}, Ekran: {display}).",
        "clipboard_bridge_stopped": "[BİLGİ] Metin pano köprüsü durduruldu.",
        "file_transfer_group": "Tek seferlik dosya aktarımı",
        "seccomp": "Seccomp sistem çağrısı filtresi",
        "seccomp_description": "Yüksek riskli çekirdek ve ad alanı çağrılarını engeller.",
        "seccomp_disabled_warning": "Uyarı: sistem çağrısı filtresi devre dışı; çekirdek saldırı yüzeyi önemli ölçüde genişler.",
        "reduced_protection": "Koruma azaltıldı",
        "security_impact": "Güvenlik etkisi",
        "high_impact": "Erişim alanı genişler",
        "logs": "Oturum günlüğü",
        "copy": "Kopyala",
        "clear": "Temizle",
        "refresh": "Tanılamayı yenile",
        "command": "Komut",
        "command_placeholder": "Komut girin (komutlar için help yazın)",
        "run": "Çalıştır",
        "language": "Dil",
        "navigation": "Bölümler",
        "theme": "Görünüm",
        "theme_dark": "Koyu",
        "theme_light": "Açık",
        "theme_system": "Sistem",
        "language_setting": "Dil",
        "language_setting_description": "SafeBox genelinde kullanılacak dili seçin.",
        "appearance_setting": "Görünüm",
        "appearance_setting_description": "Başlatıcının renk düzenini seçin.",
        "launcher_preferences": "Başlatıcı tercihleri",
        "experimental_features": "Deneysel Özellikler",
        "experimental_writable_rootfs": "Geçici yazılabilir sistem katmanı (OverlayFS)",
        "experimental_writable_rootfs_description": "Oturum içinde sistem dosyalarını değiştirmenize olanak tanır; kapanınca tüm değişiklikler silinir. Ana makine çekirdeği ortaktır; gerçek zararlı yazılım analizi için QEMU/KVM kullanın.",
        "experimental_writable_rootfs_host_disabled": "Bu kısıt yalnızca Ana Sistem (Host RO) modunda geçerlidir; tüm seçenekler için Tam İzole RootFS kullanın. Ana makine çekirdeği ortaktır; gerçek zararlı yazılım analizi için QEMU/KVM kullanın.",
        "experimental_sudo": "sudo / Yükseltilmiş yetki (Deneysel)",
        "experimental_sudo_description": "Tam İzole RootFS oturumunu konteyner root (uid=0) olarak başlatır ve sudo desteğini açar (/etc, /usr, /var yazımı veya apt için Geçici yazılabilir sistem katmanı / OverlayFS de açık olmalıdır). Sistemde newuidmap/newgidmap ve /etc/subuid–/etc/subgid varsa gerçek Multi-UID (chown/apt/sudo -u) kullanır; yoksa otomatik olarak güvenli tek-UID sarmalayıcısına düşer. Ana makinede gerçek root yetkisi vermez; ana makine çekirdeği ortaktır, gerçek zararlı yazılım analizi için QEMU/KVM kullanın.",
        "experimental_sudo_host_disabled": "Bu kısıt yalnızca Ana Sistem (Host RO) modunda geçerlidir; tüm seçenekler için Tam İzole RootFS kullanın. Ana makine çekirdeği ortaktır; gerçek zararlı yazılım analizi için QEMU/KVM kullanın.",
        "experimental_badge": "Deneysel",
        "language_turkish": "Türkçe",
        "language_english": "English",
        "appearance_system": "Sistem",
        "appearance_dark": "Koyu",
        "appearance_light": "Açık",
        "about_description": "Daha güvenli keşif için özel ve yalıtılmış bir masaüstü.",
        "about_architecture": "Mimari",
        "about_license": "Lisans",
        "about_developer": "Geliştirici",
        "github_repository": "GitHub deposu",
        "open_github": "Depoyu aç",
        "about_version_updates_group": "Sürüm ve Güncelleme",
        "update_check_btn": "Güncellemeleri Kontrol Et",
        "update_apply_btn": "Güncelle",
        "update_installing_btn": "Güncelleniyor…",
        "update_status_checking": "Kontrol ediliyor…",
        "update_status_up_to_date": "Güncel",
        "update_status_outdated": "Güncel değil",
        "update_status_outdated_latest": "Güncel değil (En son: {latest})",
        "update_status_offline": "Çevrimdışı",
        "update_status_check_failed": "Kontrol edilemedi",
        "update_confirm_title": "SafeBox v{latest} sürümüne güncellensin mi?",
        "update_confirm_deb": "Debian/Pardus/Ubuntu paket kurulumu algılandı ({target}).\n\nSafeBox resmi GitHub sürümünden {asset} ve SHA256SUMS.txt dosyalarını indirecek, SHA-256 özetini doğrulayacak ve pkexec apt install -y komutuyla kuracaktır.",
        "update_confirm_git": "Git kaynak deposu kurulumu algılandı ({path}).\n\nSafeBox yerel değişiklik olmadığını doğrulayacak, git pull --ff-only çalıştıracak ve cargo build --release --workspace --locked ile derleyecektir.",
        "update_confirm_proceed": "Şimdi Güncelle",
        "update_info_title": "Manuel Güncelleme Bilgilendirmesi",
        "update_info_snap": "SafeBox bir Snap paketi olarak çalışıyor.\n\nGüncellemek için uçbirimde şu komutu çalıştırın:\nsnap refresh safebox",
        "update_info_other": "Bu kurulum türü için otomatik paket kurulumu desteklenmiyor ({detail}).\n\nv{latest} sürümünü indirmek için resmi GitHub Sürümler sayfası açılsın mı?",
        "update_open_releases_btn": "Sürüm Sayfasını Aç",
        "update_result_ok_title": "Güncelleme tamamlandı",
        "update_result_ok_body": "Güncelleme tamamlandı. Değişikliklerin geçerli olması için SafeBox'ı yeniden başlatın.",
        "update_result_err_title": "Güncelleme tamamlanamadı",
        "update_err_dirty_git": "{path} dizininde kaydedilmemiş yerel değişiklikler bulundu. Güncellemeden önce değişikliklerinizi kaydedin veya temizleyin.",
        "update_err_git_pull": "git pull --ff-only başarısız oldu: {detail}",
        "update_err_cargo_missing": "PATH veya ~/.cargo/bin içinde cargo bulunamadı. Rust araç zincirini kurun veya GitHub Sürümler sayfasından hazır paketi indirin.",
        "update_err_cargo_build": "cargo build --release --workspace --locked başarısız oldu: {detail}",
        "update_err_release_fetch": "GitHub üzerinden sürüm dosyaları alınamadı: {detail}",
        "update_err_asset_missing": "v{latest} sürümünde gerekli dosya ({name}) bulunamadı.",
        "update_err_url_untrusted": "Resmi GitHub Sürümler adresi dışındaki güvenilmeyen indirme bağlantısı reddedildi: {url}",
        "update_err_download": "{name} indirilemedi: {detail}",
        "update_err_checksum_missing": "SHA256SUMS.txt içinde {name} için özet kaydı bulunamadı. Kurulum iptal edildi.",
        "update_err_checksum_mismatch": "{name} dosyası için SHA-256 doğrulaması başarısız oldu. Kurulum iptal edildi.",
        "update_err_pkexec_missing": "Sistemde pkexec bulunamadı. policykit-1 / pkexec paketini kurun veya paketi uçbirimden sudo apt install ile kurun.",
        "update_err_pkexec_cancelled": "Yönetici yetkilendirmesi iptal edildi veya reddedildi (çıkış kodu {code}).",
        "update_err_apt_lock": "APT/dpkg veritabanı başka bir paket yöneticisi tarafından kilitlenmiş. Diğer güncelleme araçlarını kapatıp yeniden deneyin.\n\n{detail}",
        "update_err_apt_failed": "Paket kurulumu başarısız oldu (çıkış kodu {code}):\n{detail}",
        "copied": "Günlük panoya kopyalandı.",
        "log_cleared": "Günlük temizlendi.",
        "diagnostics_refreshed": "Tanılama yenilendi.",
        "rootfs_dialog_title": "SafeBox RootFS eksik",
        "rootfs_dialog_body": "Sanal alan için temel dosya sistemi gerekiyor. Kurulum şimdi başlatılsın mı? Yönetici yetkisi gerekebilir.",
        "install": "Kur",
        "cancel": "İptal",
        "sandbox_ready_log": "SafeBox hazır (sürüm: {version}).",
        "console_help_hint": "Komut listesini görmek için 'help' yazabilirsiniz.",
        "console_help_text": "SafeBox Sürüm: {version}\n--- Kullanılabilir Komutlar ---\nhelp      : Bu yardım menüsünü gösterir\nstatus    : SafeBox durumunu gösterir\nsysinfo   : Sistem bilgilerini gösterir\npurge     : Önbelleği temizler\ndeveloper : Geliştirici modunu açar/kapatır\nclear     : Konsol ekranını temizler",
        "developer_mode_state": "Geliştirici Modu: {state}",
        "developer_cmds_hint": "Geliştirici komutları aktif. (test, test ultra ve sistem komutları: uname, vb.)",
        "developer_mode_required": "Bu komutu kullanabilmek için Geliştirici Modu (developer) aktif olmalıdır.",
        "diagnostics_starting": "[SİSTEM TESTİ BAŞLANIYOR]",
        "console_status_running": "SafeBox Durumu: Çalışıyor (PID: {pid})\nMasaüstü: {desktop}",
        "console_status_running_details": "\nEkran: {display} | RAM: {ram} | CPU: {cpu} | Ağ: {net} | Seccomp: {seccomp}",
        "console_status_idle": "SafeBox Durumu: Hazır (Çalışan oturum yok)\nMasaüstü: {desktop}",
        "console_net_shared": "Paylaşımlı",
        "console_net_isolated": "İzole",
        "console_seccomp_enabled": "Etkin",
        "console_seccomp_disabled": "Kapalı",
        "console_sysinfo": "SafeBox Sürüm: {version}\nÇekirdek: Rust (safebox-core)\nMod: {mode}\nMasaüstü: {desktop}\nRootFS: {rootfs}",
        "console_rootfs_ready": "Hazır",
        "console_rootfs_missing": "Bilinmiyor/Eksik",
        "state_on": "AÇIK",
        "state_off": "KAPALI",
        "unknown_error": "bilinmeyen hata",
        "console_purge_active": "[UYARI] SafeBox aktifken önbellek temizlenemez. Önce oturumu kapatın.",
        "console_purge_done": "Önbellek temizlendi. Öğeler: {count}",
        "console_purge_failed": "[HATA] Purge başarısız: {error}",
        "console_syntax_error": "[HATA] Geçersiz komut sözdizimi: {error}",
        "console_cmd_denied": "[HATA] '{cmd}' komutuna izin yok!",
        "console_cmd_allowed": "İzin verilen sistem komutları: {allowed}",
        "console_exit_warning": "[UYARI] Çıkış kodu: {code}",
        "console_invalid_command": "Geçersiz komut. Komutları görmek için 'help' yazın.",
        "start_select_resources": "[HATA] Lütfen RAM, CPU ve çözünürlük seçin.",
        "start_launching_log": "[BAŞLATILIYOR] Mod={mode}, Masaüstü={desktop}, RAM={ram}, CPU={cpu}, Ekran={res}, Seccomp={seccomp}...",
        "resolution_adjusted": "Ekran çalışma alanı, sanal masaüstünü {requested} boyutundan {actual} boyutuna sınırladı.",
        "engine_launch_failed": "[HATA] Engine başlatılamadı: {error}",
        "sandbox_closed_log": "[KAPANDI] Sanal alan sonlandırıldı.",
        "sandbox_stopped_by_user_log": "[BİLGİ] Sanal alan kullanıcı tarafından durduruldu.",
        "sandbox_already_running_log": "[UYARI] SafeBox zaten çalışıyor. Aynı anda birden fazla oturum açılamaz.",
        "sandbox_rootfs_missing_log": "[HATA] RootFS eksik. Kurulum gerekiyor.",
        "sandbox_squashfs_mount_failed_log": "[HATA] Gömülü RootFS imajı bağlanamadı veya açılamadı (SquashFS/FUSE hatası).",
        "sandbox_cgroup_failed_log": "[HATA] cgroup v2 / systemd-run kaynak sınırları uygulanamadığı için sanal alan başlatılamadı (Hata kodu: 107). systemd --user ve cgroup v2 desteğini kontrol edin.",
        "sandbox_unexpected_exit_log": "[HATA] Beklenmeyen kapanış (Hata kodu: {code})",
        "sandbox_error_details_header": "--- Hata Detayı ---",
        "sandbox_error_dialog_title": "SafeBox başlatılamadı",
        "sandbox_error_dialog_body": "Sanal alan beklenmedik şekilde sonlandı (Hata kodu: {code}).\n\n{detail}",
        "sandbox_error_dialog_no_detail": "Ayrıntılar için oturum günlüğünü kontrol edin.",
        "sandbox_error_dialog_log_read_failed": "Engine günlüğü okunamadı: {error}",
        "close": "Kapat",
        "pids_limit": "Aynı anda açılabilecek program sayısı",
        "pids_limit_description": "Bir programın yüzlerce kopya açıp bilgisayarı kilitlemesini engeller.",
        "pids_limit_512": "512 (Sıkı)",
        "pids_limit_1536": "1536 (Varsayılan)",
        "pids_limit_2048": "2048 (Esnek)",
        "disable_swap": "Disk belleğini (swap) kullanmasın",
        "disable_swap_description": "Bellek dolduğunda sanal alanın ana bilgisayarın diskini kullanıp sistemi yavaşlatmasını önler.",
        "pids_usage": "Çalışan görev sayısı",
        "strict_seccomp": "Yerel ağ bağlantılarını da tamamen kes",
        "strict_seccomp_description": "Ağ kapalıyken içerideki programların kendi içinde (localhost) bile bağlantı açmasını engeller. Günlük kullanım için kapalı kalabilir.",
        "strict_seccomp_net_note": "Ağ erişimi açık olduğu için bu koruma uygulanmıyor.",
        "landlock_sudo_disabled": "Deneysel sudo açık olduğu için bu koruma uygulanmıyor.",
        "share_quarantine_overlap_note": "Not: Doğrudan yazılabilir paylaşılan klasör açıkken karantina klasörünün tek yönlü koruma sınırı aşılabilir.",
        "cpu_description": "Sanal alanın kullanabileceği en fazla işlemci çekirdeği (1–{max_cpu}).",
        "cpu_limit_clamped_max": "Sistem sınırına ({max_val} çekirdek) indirildi.",
        "cpu_limit_clamped_min": "En düşük izin verilen değere ({min_val} çekirdek) ayarlandı.",
        "cpu_limit_invalid": "{min_val} ile {max_val} arasında geçerli bir sayı girin.",
        "memory_mb_description": "MB cinsinden RAM sınırı (sistem toplamı: {total} MB). /home/safebox ve /tmp bellek içi tmpfs olarak bağlanır (çekirdek %50 RAM varsayılanıyla ~{tmpfs_gib} GiB görünür, cgroup RAM sınırına tabidir) ve kapanınca sıfırlanır.",
        "memory_mb_high_warning": "Uyarı: {selected} MB, kullanılabilir belleğe (~{avail} MB / toplam {total} MB) çok yakın veya üzerinde; sistemi yavaşlatabilir. /home/safebox tmpfs alanı ~{tmpfs_gib} GiB (%50 RAM) görünür.",
        "memory_limit_clamped_max": "Sistem RAM sınırına ({max_val} MB) indirildi.",
        "memory_limit_clamped_min": "En düşük izin verilen değere ({min_val} MB) ayarlandı.",
        "memory_limit_invalid": "{min_val} ile {max_val} MB arasında geçerli bir sayı girin.",
        "fullscreen_enter": "Tam Ekran (F11)",
        "fullscreen_exit": "Tam Ekrandan Çık (F11 / Esc)",
        "start_fullscreen": "Tam ekran başlat",
        "start_fullscreen_description": "Sanal masaüstünü tam ekran açar. Çıkmak için pencereyi kapatın veya Ctrl+Shift ile fare/klavye odağını bırakıp masaüstünüzden geçin.",
        "clipboard_size_limit": "Pano boyut sınırı",
        "clipboard_size_limit_description": "Her pano aktarımında izin verilen en büyük düz metin boyutu.",
        "clipboard_size_64k": "64 KiB",
        "clipboard_size_256k": "256 KiB (Varsayılan)",
        "clipboard_size_1m": "1 MiB",
        "identity_mask": "Bilgisayar adını ve saat dilimini gizle",
        "identity_mask_description": "Her açılışta rastgele bir bilgisayar adı verir, saati UTC ve dili İngilizce yaparak takip edilmeyi zorlaştırır.",
        "quarantine_export": "Güvenli dosya çıkarma klasörü",
        "quarantine_export_description": "İçeriden dışarı dosya alırken yalnızca normal dosyaları ~/SafeBox-Karantina klasörüne taşır ve program gibi çalıştırılmalarını engeller.",
        "landlock_lsm": "Ek dosya erişim kilidi",
        "landlock_lsm_description": "İçerideki programların yalnızca izin verilen klasörlere dokunmasına izin verir. Sisteminiz desteklemiyorsa veya deneysel sudo açıksa otomatik atlanır.",
        "non_dumpable": "Başlangıç aşaması bellek korumasını artır",
        "non_dumpable_description": "Program başlamadan önceki hazırlık aşamasını ekstra korur. Çalışma sırasındaki temel koruma zaten otomatik etkindir.",
        "watchdog_event_pids_max": "[WATCHDOG] Cgroup PID sınırı aşıldı (+{delta}, toplam: {total}) — yeni süreç oluşturma engellendi.",
        "watchdog_event_mem_high": "[WATCHDOG] Cgroup bellek yüksek eşiği aşıldı (+{delta}, toplam: {total}).",
        "watchdog_event_mem_max": "[WATCHDOG] Cgroup bellek sınırı aşıldı (+{delta}, toplam: {total}).",
        "watchdog_event_mem_oom": "[WATCHDOG] Cgroup OOM (bellek tükenmesi) olayı algılandı (+{delta}, toplam: {total}).",
        "watchdog_event_mem_oom_kill": "[WATCHDOG] Cgroup OOM killer bir sanal alan sürecini sonlandırdı (+{delta}, toplam: {total}).",
        "watchdog_event_clip_truncated": "[WATCHDOG] Pano metni ({direction}) boyut sınırını aştı ({original} B > {limit} B) ve kırpıldı.",
        "watchdog_event_clip_sanitized": "[WATCHDOG] Sanal alan panosundan {removed} güvensiz kontrol/ANSI/BiDi karakteri temizlendi.",
    },
}


def bundled_rootfs_squashfs_path(share_dir=None):
    """Return the path to a valid bundled rootfs.squashfs image if present."""
    if share_dir is not None:
        candidates = [os.path.join(share_dir, "rootfs.squashfs")]
    else:
        candidates = []
        env_share = os.environ.get("SAFEBOX_SHARE_DIR")
        if env_share:
            candidates.append(os.path.join(env_share, "rootfs.squashfs"))
        candidates.append(
            os.path.join(os.path.dirname(os.path.abspath(__file__)), "rootfs.squashfs")
        )
        candidates.append("/usr/share/safebox/rootfs.squashfs")
    for path in candidates:
        try:
            if os.path.isfile(path) and os.path.getsize(path) >= 96:
                with open(path, "rb") as fh:
                    if fh.read(4) == b"hsqs":
                        return path
        except OSError:
            continue
    return None


def has_bundled_rootfs_squashfs(share_dir=None):
    """Return True when a pre-baked SquashFS RootFS image is available."""
    return bundled_rootfs_squashfs_path(share_dir) is not None


def default_user_settings(share_dir=None):
    """Return safe launcher preferences without any sandbox permission state."""
    default_ram_gb = min(4, max(available_ram_limits()))
    min_mb, max_mb = ram_mb_bounds()
    default_ram_mb = max(min_mb, min(max_mb, default_ram_gb * 1024))
    return {
        "language": "tr",
        "theme": "system",
        "cpu_limit": max(1, allowed_cpu_count() // 2),
        "ram_limit": default_ram_gb,
        "ram_limit_mb": default_ram_mb,
        "resolution": "1024x576",
        "start_fullscreen": False,
        "sandbox_mode": "rootfs",
        "desktop_environment": "xfce",
        "watchdog_enabled": True,
    }


def is_host_desktop_installed(desktop, which=shutil.which):
    """Return True if the selected desktop session binary is installed on the host."""
    binaries = HOST_DESKTOP_BINARIES.get(desktop, ())
    return any(bool(which(binary)) for binary in binaries)


def available_resolutions(workarea_width, workarea_height, monitor_size=None):
    """Return standard launcher modes.

    With ``monitor_size`` every standard mode that fits the physical monitor is
    listed; otherwise only modes fitting the workarea and Xephyr frame are.
    """
    try:
        if monitor_size:
            max_width, max_height = int(monitor_size[0]), int(monitor_size[1])
        else:
            max_width = max(800, int(workarea_width) - XEPHYR_FRAME_WIDTH_MARGIN)
            max_height = max(600, int(workarea_height) - XEPHYR_FRAME_HEIGHT_MARGIN)
    except (TypeError, ValueError, IndexError):
        return RESOLUTIONS
    return tuple(
        resolution
        for resolution in RESOLUTIONS
        if (
            int(resolution.split("x", 1)[0]) <= max_width
            and int(resolution.split("x", 1)[1]) <= max_height
        )
    )


def fit_resolution_to_workarea(resolution, workarea_width, workarea_height):
    """Keep the requested Xephyr size within the host workarea and window frame."""
    try:
        requested_width, requested_height = (
            int(part) for part in resolution.lower().split("x", 1)
        )
    except (AttributeError, TypeError, ValueError):
        requested_width, requested_height = float("inf"), float("inf")
    candidates = [
        tuple(int(part) for part in candidate.split("x", 1))
        for candidate in available_resolutions(workarea_width, workarea_height)
        if (
            int(candidate.split("x", 1)[0]) <= requested_width
            and int(candidate.split("x", 1)[1]) <= requested_height
        )
    ]
    if not candidates:
        candidates = [
            tuple(int(part) for part in candidate.split("x", 1))
            for candidate in available_resolutions(workarea_width, workarea_height)
        ]
    if not candidates:
        return "800x600"
    width, height = max(candidates, key=lambda size: size[0] * size[1])
    return f"{width}x{height}"


def resolution_exceeds_workarea(resolution, workarea_width, workarea_height):
    """Return True when a listed mode is taller/wider than the usable Xephyr area."""
    return resolution not in available_resolutions(workarea_width, workarea_height)


_TZ_NAME_RE = re.compile(r"^[A-Za-z0-9_+\-]+(?:/[A-Za-z0-9_+\-]+){0,2}$")


def host_timezone_name(environ=None, timezone_path="/etc/timezone", localtime_path="/etc/localtime"):
    """Return a safe IANA timezone name (e.g. Europe/Istanbul) or None."""
    environ = os.environ if environ is None else environ
    candidates = [environ.get("TZ", "").strip().lstrip(":")]
    try:
        with open(timezone_path, "r", encoding="utf-8") as handle:
            candidates.append(handle.readline().strip())
    except (OSError, UnicodeDecodeError):
        pass
    try:
        target = os.readlink(localtime_path)
        if "zoneinfo/" in target:
            candidates.append(target.split("zoneinfo/", 1)[1])
    except OSError:
        pass
    for name in candidates:
        if name and ".." not in name and _TZ_NAME_RE.match(name):
            return name
    return None


def total_memory_bytes(meminfo_path="/proc/meminfo"):
    """Read host RAM from MemTotal, returning None when it cannot be determined."""
    try:
        with open(meminfo_path, "r", encoding="ascii") as meminfo:
            for line in meminfo:
                if line.startswith("MemTotal:"):
                    return int(line.split()[1]) * 1024
    except (OSError, ValueError, IndexError):
        return None
    return None


def available_ram_limits(memory_bytes=None):
    """Keep RAM choices below host total memory with a 1 GiB host reserve."""
    if memory_bytes is None:
        memory_bytes = total_memory_bytes()
    if not isinstance(memory_bytes, int) or memory_bytes <= 0:
        return RAM_LIMITS
    total_gib = memory_bytes // (1024**3)
    max_sandbox_gib = max(1, total_gib - 1)
    return tuple(limit for limit in RAM_LIMITS if limit <= max_sandbox_gib)


def ram_limit_exceeds_safe_headroom(selected_gib, memory_bytes=None):
    """Return host total GiB when selected RAM leaves <=25% headroom on the host."""
    if memory_bytes is None:
        memory_bytes = total_memory_bytes()
    if not isinstance(memory_bytes, int) or memory_bytes <= 0:
        return None
    total_gib = memory_bytes // (1024**3)
    if total_gib <= 0:
        return None
    if selected_gib * 4 >= total_gib * 3 or selected_gib >= max(1, total_gib - 1):
        return total_gib
    return None


def total_memory_mb(memory_bytes=None):
    """Return real host total RAM in MiB from /proc/meminfo (fallback 4096)."""
    if memory_bytes is None:
        memory_bytes = total_memory_bytes()
    if not isinstance(memory_bytes, int) or memory_bytes <= 0:
        return 4096
    return max(256, memory_bytes // (1024 * 1024))


def ram_mb_bounds(memory_bytes=None, allow_low_min=False):
    """Return (min_mb, max_mb) derived from host MemTotal."""
    max_mb = total_memory_mb(memory_bytes)
    if allow_low_min or max_mb < 512:
        min_mb = min(256, max_mb)
    else:
        min_mb = 512
    return (min_mb, max_mb)


def available_memory_bytes(meminfo_path="/proc/meminfo"):
    """Read host MemAvailable from /proc/meminfo, returning None if unavailable."""
    try:
        with open(meminfo_path, "r", encoding="ascii") as meminfo:
            for line in meminfo:
                if line.startswith("MemAvailable:"):
                    return int(line.split()[1]) * 1024
    except (OSError, ValueError, IndexError):
        return None
    return None


def available_memory_mb(avail_bytes=None, meminfo_path="/proc/meminfo"):
    """Return host currently available RAM in MiB when readable, else None."""
    if avail_bytes is None:
        avail_bytes = available_memory_bytes(meminfo_path=meminfo_path)
    if not isinstance(avail_bytes, int) or avail_bytes <= 0:
        return None
    return max(1, avail_bytes // (1024 * 1024))


def ram_mb_exceeds_safe_headroom(selected_mb, memory_bytes=None, available_bytes=None):
    """Return host total MiB when selected RAM >= 80% of MemTotal or >= 90% of MemAvailable."""
    if not isinstance(selected_mb, int) or selected_mb <= 0:
        return None
    total_mb = total_memory_mb(memory_bytes)
    if available_bytes is not None:
        avail_mb = available_memory_mb(avail_bytes=available_bytes)
    elif memory_bytes is None:
        avail_mb = available_memory_mb()
    else:
        avail_mb = None
    if selected_mb * 100 >= total_mb * 80 or (
        avail_mb is not None and selected_mb * 100 >= avail_mb * 90
    ):
        return total_mb
    return None


def clamp_stepper_value(raw_text, min_val, max_val, current_val):
    """Validate and clamp typed integer stepper input; returns (value, status)."""
    text = (raw_text or "").strip()
    if not text or not (text.isascii() and text.isdigit()):
        return (max(min_val, min(max_val, int(current_val))), "invalid")
    parsed = int(text)
    if parsed < min_val:
        return (min_val, "below_min")
    if parsed > max_val:
        return (max_val, "above_max")
    return (parsed, None)


def _settings_path(config_home=None):
    if config_home is None:
        config_home = os.environ.get("XDG_CONFIG_HOME")
        if not config_home:
            config_home = os.path.expanduser("~/.config")
    return os.path.join(config_home, "safebox", "settings.json")


def _validated_settings(settings):
    defaults = default_user_settings()
    if not isinstance(settings, dict):
        return defaults

    language = settings.get("language")
    theme = settings.get("theme")
    cpu_limit = settings.get("cpu_limit")
    ram_limit = settings.get("ram_limit")
    ram_limit_mb = settings.get("ram_limit_mb")
    resolution = settings.get("resolution")
    start_fullscreen = settings.get("start_fullscreen", defaults["start_fullscreen"])
    sandbox_mode = settings.get("sandbox_mode")
    desktop_environment = settings.get("desktop_environment")
    watchdog_enabled = settings.get("watchdog_enabled", defaults["watchdog_enabled"])
    if language not in ("tr", "en"):
        language = defaults["language"]
    if theme not in ("system", "dark", "light"):
        theme = defaults["theme"]
    if isinstance(cpu_limit, bool) or not isinstance(cpu_limit, int):
        cpu_limit = defaults["cpu_limit"]
    if not 1 <= cpu_limit <= max(1, allowed_cpu_count()):
        cpu_limit = defaults["cpu_limit"]
    if isinstance(ram_limit, bool) or not isinstance(ram_limit, int):
        ram_limit = defaults["ram_limit"]
    if ram_limit not in available_ram_limits():
        ram_limit = defaults["ram_limit"]
    low_min_mb, max_mb = ram_mb_bounds(allow_low_min=True)
    if isinstance(ram_limit_mb, bool) or not isinstance(ram_limit_mb, int):
        ram_limit_mb = max(low_min_mb, min(max_mb, ram_limit * 1024))
    else:
        ram_limit_mb = max(low_min_mb, min(max_mb, ram_limit_mb))
    if resolution not in RESOLUTIONS:
        resolution = defaults["resolution"]
    if not isinstance(start_fullscreen, bool):
        start_fullscreen = defaults["start_fullscreen"]
    if sandbox_mode not in SANDBOX_MODES:
        sandbox_mode = defaults["sandbox_mode"]
    if desktop_environment not in DESKTOP_ENVIRONMENTS:
        desktop_environment = defaults["desktop_environment"]
    if not isinstance(watchdog_enabled, bool):
        watchdog_enabled = defaults["watchdog_enabled"]
    return {
        "language": language,
        "theme": theme,
        "cpu_limit": cpu_limit,
        "ram_limit": ram_limit,
        "ram_limit_mb": ram_limit_mb,
        "resolution": resolution,
        "start_fullscreen": start_fullscreen,
        "sandbox_mode": sandbox_mode,
        "desktop_environment": desktop_environment,
        "watchdog_enabled": watchdog_enabled,
    }


def security_profile_settings(profile):
    """Return transient RootFS starting preset flags; permission values are never persisted."""
    profiles = {
        "strict": {
            "sandbox_mode": "rootfs",
            "seccomp": True,
            "network": False,
            "audio": False,
            "shared_folder": False,
            "overlayfs": False,
            "experimental_sudo": False,
            "clipboard_mode": "off",
        },
        "balanced": {
            "sandbox_mode": "rootfs",
            "seccomp": True,
            "network": True,
            "audio": True,
            "shared_folder": False,
            "overlayfs": False,
            "experimental_sudo": False,
            "clipboard_mode": "off",
        },
        "dev": {
            "sandbox_mode": "rootfs",
            "seccomp": True,
            "network": True,
            "audio": True,
            "shared_folder": False,
            "overlayfs": True,
            "experimental_sudo": False,
            "clipboard_mode": "off",
        },
    }
    if profile not in profiles:
        raise ValueError(f"Unknown security profile: {profile}")
    return profiles[profile].copy()


def detect_active_security_profile(
    *,
    sandbox_mode,
    seccomp,
    network,
    audio,
    shared_folder,
    overlayfs=False,
    experimental_sudo=False,
    clipboard_mode="off",
    strict_seccomp=DEFAULT_PERMISSIONS.strict_seccomp,
    identity_mask=DEFAULT_PERMISSIONS.identity_mask,
    quarantine_export=DEFAULT_PERMISSIONS.quarantine_export,
    landlock=DEFAULT_PERMISSIONS.landlock,
    non_dumpable=DEFAULT_PERMISSIONS.non_dumpable,
    pids_max=DEFAULT_PIDS_MAX,
    disable_swap=DEFAULT_PERMISSIONS.disable_swap,
    clipboard_max_bytes=DEFAULT_PERMISSIONS.clipboard_max_bytes,
):
    """Identify whether current runtime toggles match Strict, Balanced, Dev, or Custom."""
    if (
        bool(strict_seccomp) != DEFAULT_PERMISSIONS.strict_seccomp
        or bool(identity_mask) != DEFAULT_PERMISSIONS.identity_mask
        or bool(quarantine_export) != DEFAULT_PERMISSIONS.quarantine_export
        or bool(landlock) != DEFAULT_PERMISSIONS.landlock
        or bool(non_dumpable) != DEFAULT_PERMISSIONS.non_dumpable
        or int(pids_max) != DEFAULT_PIDS_MAX
        or bool(disable_swap) != DEFAULT_PERMISSIONS.disable_swap
        or int(clipboard_max_bytes) != DEFAULT_PERMISSIONS.clipboard_max_bytes
    ):
        return "custom"
    current = {
        "sandbox_mode": sandbox_mode,
        "seccomp": bool(seccomp),
        "network": bool(network),
        "audio": bool(audio),
        "shared_folder": bool(shared_folder),
        "overlayfs": bool(overlayfs),
        "experimental_sudo": bool(experimental_sudo),
        "clipboard_mode": clipboard_mode if clipboard_mode in CLIPBOARD_MODES else "off",
    }
    for profile in SECURITY_PROFILES:
        if current == security_profile_settings(profile):
            return profile
    return "custom"


def profile_index_for_state(
    *,
    sandbox_mode,
    seccomp,
    network,
    audio,
    shared_folder,
    overlayfs=False,
    experimental_sudo=False,
    clipboard_mode="off",
):
    """Return the selected SECURITY_PROFILES index matching current mode and toggles."""
    profile = detect_active_security_profile(
        sandbox_mode=sandbox_mode,
        seccomp=seccomp,
        network=network,
        audio=audio,
        shared_folder=shared_folder,
        overlayfs=overlayfs,
        experimental_sudo=experimental_sudo,
        clipboard_mode=clipboard_mode,
    )
    if profile in SECURITY_PROFILES:
        return SECURITY_PROFILES.index(profile)
    if overlayfs:
        return SECURITY_PROFILES.index("dev")
    if network or audio or shared_folder:
        return SECURITY_PROFILES.index("balanced")
    return SECURITY_PROFILES.index("strict")


_CGROUP_EVENT_FIELDS = (
    ("pids_events_max", "watchdog_event_pids_max"),
    ("memory_events_high", "watchdog_event_mem_high"),
    ("memory_events_max", "watchdog_event_mem_max"),
    ("memory_events_oom", "watchdog_event_mem_oom"),
    ("memory_events_oom_kill", "watchdog_event_mem_oom_kill"),
)


def detect_cgroup_event_deltas(status, previous_counters=None):
    """Compare cgroup v2 event counters from status JSON and return (updated_counters, new_events)."""
    if not isinstance(status, dict) or not status.get("running"):
        return {}, []
    prev = dict(previous_counters) if isinstance(previous_counters, dict) else {}
    updated = dict(prev)
    events = []
    for field, message_key in _CGROUP_EVENT_FIELDS:
        val = status.get(field)
        if type(val) is not int or val < 0:
            continue
        old = prev.get(field, 0)
        if val > old:
            events.append((message_key, val - old, val))
        updated[field] = val
    return updated, events


def _watchdog_thresholds(status):
    engine_limit = status.get("watchdog_engine_stale_secs")
    desktop_limit = status.get("watchdog_desktop_stale_secs")
    if type(engine_limit) is not int or engine_limit < 1:
        engine_limit = WATCHDOG_STALE_SECONDS
    if type(desktop_limit) is not int or desktop_limit < 1:
        desktop_limit = WATCHDOG_DESKTOP_STALE_SECONDS
    return engine_limit, desktop_limit


def assess_watchdog_health(status, enabled=True, previous_strikes=0):
    """Evaluate engine, Xephyr, and desktop health with hysteresis against spikes."""
    if not isinstance(status, dict) or not enabled or not status.get("running"):
        return "idle", 0, False, None

    engine_limit, desktop_limit = _watchdog_thresholds(status)
    age = status.get("watchdog_age_secs")
    desktop_age = status.get("desktop_age_secs")
    xephyr_alive = status.get("xephyr_alive")
    bwrap_alive = status.get("bwrap_alive")
    engine_alive = status.get("engine_alive")
    desktop_responsive = status.get("desktop_responsive")

    suspect_state = None
    reason_key = None
    immediate = False

    if xephyr_alive is False:
        suspect_state = "xephyr_dead"
        reason_key = "status_xephyr_dead"
        immediate = True
    elif bwrap_alive is False and engine_alive is True:
        if status.get("health_state") == "starting":
            return "healthy", 0, False, None
        suspect_state = "degraded"
        reason_key = "status_degraded"
    elif type(age) is not int or age >= engine_limit:
        suspect_state = "engine_unresponsive"
        reason_key = "status_unresponsive"
        immediate = type(age) is int and age >= engine_limit * 2
    elif desktop_responsive is False or (
        type(desktop_age) is int and desktop_age >= desktop_limit
    ):
        suspect_state = "desktop_unresponsive"
        reason_key = "status_desktop_unresponsive"
        immediate = type(desktop_age) is int and desktop_age >= desktop_limit * 2

    if suspect_state is None:
        return "healthy", 0, False, None

    strikes = max(0, previous_strikes) + 1
    if immediate or strikes >= WATCHDOG_STRIKE_THRESHOLD:
        return suspect_state, strikes, True, reason_key
    return "checking", strikes, False, None


def watchdog_is_stale(status, enabled=True):
    """Return whether a running sandbox has a stale engine heartbeat or unresponsive desktop."""
    if not isinstance(status, dict) or not enabled or not status.get("running"):
        return False
    engine_limit, desktop_limit = _watchdog_thresholds(status)
    age = status.get("watchdog_age_secs")
    desktop_age = status.get("desktop_age_secs")
    if status.get("xephyr_alive") is False or status.get("desktop_responsive") is False:
        return True
    if status.get("bwrap_alive") is False and status.get("engine_alive") is True:
        if status.get("health_state") != "starting":
            return True
    if type(age) is not int or age >= engine_limit:
        return True
    return type(desktop_age) is int and desktop_age >= desktop_limit


def validate_import_file_candidate(
    file_path, running=False, max_bytes=MAX_IMPORT_FILE_BYTES
):
    """Validate an import-file selection before spawning safebox-core."""
    if running:
        return False, "import_file_running_error", {}
    if not file_path or not isinstance(file_path, str):
        return False, "import_file_local_error", {}
    try:
        if os.path.islink(file_path):
            return False, "import_file_invalid_error", {}
        file_stat = os.lstat(file_path)
        if not stat.S_ISREG(file_stat.st_mode):
            return False, "import_file_invalid_error", {}
        size = file_stat.st_size
    except (OSError, ValueError):
        return False, "import_file_invalid_error", {}
    if size > max_bytes:
        return (
            False,
            "import_file_too_large",
            {"name": os.path.basename(file_path) or file_path},
        )
    return True, None, {}


def format_memory_usage(memory_bytes):
    if type(memory_bytes) is not int or memory_bytes < 0:
        return None
    mebibytes = memory_bytes / (1024 * 1024)
    if mebibytes >= 1024:
        return f"{mebibytes / 1024:.1f} GiB"
    return f"{mebibytes:.0f} MiB"


def calculate_cpu_usage_percent(current_usec, previous_usec, elapsed_seconds, cpu_limit):
    if (
        type(current_usec) is not int
        or type(previous_usec) is not int
        or current_usec < previous_usec
        or elapsed_seconds <= 0
        or type(cpu_limit) is not int
        or cpu_limit < 1
    ):
        return None
    percent = (current_usec - previous_usec) / (elapsed_seconds * 1_000_000 * cpu_limit) * 100
    return round(min(100.0, max(0.0, percent)), 1)


def next_cpu_sample_state(
    current_usec,
    now,
    last_sample,
    cpu_limit,
    min_window_seconds=MIN_CPU_SAMPLE_WINDOW_SECONDS,
):
    """Compute smoothed CPU% only once elapsed >= min_window_seconds to avoid manual-refresh spikes.

    Returns `(percent, new_last_sample, hold_previous_display)`.
    """
    if type(current_usec) is not int:
        return None, None, False
    if last_sample is None:
        return None, (current_usec, now), False
    previous_usec, previous_time = last_sample
    elapsed = now - previous_time
    if elapsed < min_window_seconds:
        return None, last_sample, True
    percent = calculate_cpu_usage_percent(current_usec, previous_usec, elapsed, cpu_limit)
    return percent, (current_usec, now), False


def load_user_settings(config_home=None):
    """Load allowlisted, validated launcher preferences; ignore permission fields."""
    try:
        with open(_settings_path(config_home), "r", encoding="utf-8") as settings_file:
            settings = json.load(settings_file)
    except (OSError, ValueError, UnicodeError):
        return default_user_settings()
    return _validated_settings(settings)


def save_user_settings(settings, config_home=None):
    """Atomically save only validated, non-security-sensitive launcher preferences."""
    path = _settings_path(config_home)
    directory = os.path.dirname(path)
    temporary_path = None
    try:
        os.makedirs(directory, mode=0o700, exist_ok=True)
        with tempfile.NamedTemporaryFile(
            mode="w", encoding="utf-8", dir=directory, prefix=".settings-", delete=False
        ) as settings_file:
            temporary_path = settings_file.name
            os.chmod(temporary_path, 0o600)
            json.dump(_validated_settings(settings), settings_file, indent=2)
            settings_file.write("\n")
        os.replace(temporary_path, path)
        return True
    except OSError:
        if temporary_path:
            try:
                os.unlink(temporary_path)
            except OSError:
                pass
        return False


def translate(language, key, **values):
    """Return a localized string, falling back to English for unknown keys."""
    template = TRANSLATIONS.get(language, TRANSLATIONS["en"]).get(
        key, TRANSLATIONS["en"].get(key, key)
    )
    return template.format(**values)


def cpu_list_count(spec):
    count = 0
    try:
        for item in spec.split(","):
            if not item:
                return None
            if "-" in item:
                start, end = (int(value) for value in item.split("-", 1))
                if start < 0 or end < start:
                    return None
                count += end - start + 1
            else:
                cpu = int(item)
                if cpu < 0:
                    return None
                count += 1
    except ValueError:
        return None
    return count or None


def allowed_cpu_count():
    host_count = os.cpu_count() or multiprocessing.cpu_count() or 1
    if hasattr(os, "sched_getaffinity"):
        try:
            allowed = os.sched_getaffinity(0)
            if allowed:
                return min(host_count, len(allowed))
        except (AttributeError, OSError):
            pass
    try:
        with open("/proc/self/status", "r", encoding="utf-8") as status_file:
            spec = next(
                (
                    line.split(":", 1)[1].strip()
                    for line in status_file
                    if line.startswith("Cpus_allowed_list:")
                ),
                "",
            )
    except OSError:
        spec = ""
    return min(host_count, cpu_list_count(spec) or host_count)


def get_app_version(metadata_paths=None):
    """Read the installed/project version from package metadata, never a UI constant."""
    snap_version = os.environ.get("SNAP_VERSION")
    if snap_version and os.environ.get("SNAP_NAME") == "safebox":
        return snap_version
    if metadata_paths is None:
        source_root = os.path.abspath(
            os.path.join(os.path.dirname(__file__), "..", "..", "..")
        )
        metadata_paths = [
            os.path.join(source_root, "debian", "changelog"),
            "/usr/share/doc/safebox/changelog.Debian.gz",
            "/usr/share/doc/safebox/changelog.gz",
        ]
    pattern = re.compile(r"^safebox \(([^)]+)\)")
    for path in metadata_paths:
        try:
            opener = gzip.open if path.endswith(".gz") else open
            with opener(path, "rt", encoding="utf-8") as metadata_file:
                match = pattern.match(metadata_file.readline())
            if match:
                return match.group(1).split("-", 1)[0]
        except (OSError, UnicodeError):
            continue
    return FALLBACK_APP_VERSION


def _is_trusted_root_executable(path):
    """Return True only for root-owned, non-symlink executables in a trusted root-owned directory."""
    try:
        parent = os.path.dirname(os.path.abspath(path))
        parent_st = os.lstat(parent)
        if (
            stat.S_ISLNK(parent_st.st_mode)
            or not stat.S_ISDIR(parent_st.st_mode)
            or parent_st.st_uid != 0
            or (parent_st.st_mode & 0o022) != 0
        ):
            return False
        file_st = os.lstat(path)
        if (
            stat.S_ISLNK(file_st.st_mode)
            or not stat.S_ISREG(file_st.st_mode)
            or file_st.st_uid != 0
            or (file_st.st_mode & 0o022) != 0
        ):
            return False
        return os.access(path, os.X_OK)
    except OSError:
        return False


def resolve_bin(binary_name):
    """Resolve an executable across Snap, a source build, PATH, and /usr/bin."""
    snap_dir = os.environ.get("SNAP")
    candidates = []
    if snap_dir:
        candidates.extend(
            (
                os.path.join(snap_dir, "usr", "bin", binary_name),
                os.path.join(snap_dir, "bin", binary_name),
            )
        )

    usr_root = os.path.dirname(os.path.dirname(os.path.dirname(os.path.abspath(__file__))))
    repo_root = os.path.dirname(usr_root)
    is_source_checkout = (
        os.path.isfile(os.path.join(repo_root, "Cargo.toml"))
        and os.path.isdir(os.path.join(repo_root, "crates", "safebox-core"))
    )
    if binary_name == "safebox-setup" and not is_source_checkout:
        trusted_candidates = list(candidates)
        trusted_candidates.append("/usr/bin/safebox-setup")
        for path in trusted_candidates:
            if _is_trusted_root_executable(path):
                return path
        return ""
    if is_source_checkout:
        candidates.extend(
            (
                os.path.join(repo_root, "target", "release", binary_name),
                os.path.join(repo_root, "target", "debug", binary_name),
            )
        )
    path_binary = shutil.which(binary_name)
    if path_binary:
        candidates.append(path_binary)
    candidates.extend(
        (
            os.path.join(usr_root, "bin", binary_name),
            os.path.join("/usr/bin", binary_name),
        )
    )
    for path in candidates:
        if os.path.isfile(path) and os.access(path, os.X_OK):
            return path
    return os.path.join("/usr/bin", binary_name)


def parse_host_mode_status(status):
    """Return readiness and missing tools, or None readiness for an old/malformed core."""
    if not isinstance(status, dict):
        return None, None
    ready = status.get("host_mode_ok")
    if not isinstance(ready, bool):
        return None, None
    if ready:
        return True, ()
    missing = status.get("host_mode_missing")
    if not isinstance(missing, list) or not all(isinstance(item, str) for item in missing):
        return None, None
    return False, tuple(missing)


def runtime_dir():
    """Return the per-user runtime directory shared with safebox-core."""
    xdg = os.environ.get("XDG_RUNTIME_DIR")
    if xdg and os.path.isdir(xdg) and os.access(xdg, os.W_OK):
        return os.path.join(xdg, "safebox")
    return os.path.expanduser("~/.local/share/safebox/run")


def poll_interval_seconds(status, *, busy=False):
    """Return 2s polling while active/busy and 10s when idle."""
    if busy or (isinstance(status, dict) and status.get("running") is True):
        return ACTIVE_POLL_INTERVAL_SECONDS
    return IDLE_POLL_INTERVAL_SECONDS


def _stat_signature(path):
    try:
        st = os.lstat(path)
    except OSError:
        return None
    return (st.st_mtime_ns, st.st_size, st.st_ino)


def idle_runtime_fingerprint(rt_dir, rootfs_path="/var/lib/safebox/rootfs"):
    """Lightweight stat fingerprint for detecting external runtime/RootFS changes while idle."""
    rootfs_marker = (
        rootfs_path
        if isinstance(rootfs_path, str) and rootfs_path.endswith(".squashfs")
        else os.path.join(rootfs_path, ".safebox-rootfs-complete")
    )
    return (
        _stat_signature(os.path.join(rt_dir, "safebox-state.json")),
        _stat_signature(os.path.join(rt_dir, "safebox-bwrap.json")),
        _stat_signature(os.path.join(rt_dir, "safebox-core.pid")),
        _stat_signature(rootfs_marker),
    )


def should_skip_idle_poll(
    status,
    *,
    busy=False,
    diagnostic=None,
    previous_fingerprint=None,
    current_fingerprint=None,
):
    """Return True when the sandbox is idle, healthy, and runtime/RootFS files did not change."""
    if busy or diagnostic is not None:
        return False
    if not isinstance(status, dict) or not status:
        return False
    if status.get("running") is not False or status.get("host_mode_ok") is not True:
        return False
    if previous_fingerprint is None or current_fingerprint is None:
        return False
    return previous_fingerprint == current_fingerprint


_ANSI_OSC_RE = re.compile(r"\x1b\][^\x07\x1b]*(?:\x07|\x1b\\)")
_ANSI_CSI_RE = re.compile(r"\x1b\[[0-?]*[ -/]*[@-~]")
_BIDI_OVERRIDE_CHARS = frozenset(
    "\u202a\u202b\u202c\u202d\u202e\u2066\u2067\u2068\u2069\u200e\u200f\u061c"
)


def sanitize_guest_clipboard_text(text):
    """Strip NUL, ANSI/OSC escape sequences, and BiDi override characters from guest text."""
    if not text:
        return text
    cleaned = _ANSI_OSC_RE.sub("", text)
    cleaned = _ANSI_CSI_RE.sub("", cleaned)
    cleaned = cleaned.replace("\x1b", "").replace("\x00", "")
    return "".join(ch for ch in cleaned if ch not in _BIDI_OVERRIDE_CHARS)


def detect_clipboard_tool(which=shutil.which):
    """Return ('xsel', path) or ('xclip', path) for X11 text clipboard bridging, or (None, None)."""
    for tool in ("xsel", "xclip"):
        resolved = which(tool)
        if resolved:
            return tool, resolved
    return None, None


class TextClipboardBridge:
    """Lightweight text-only X11 clipboard bridge between host DISPLAY and Xephyr DISPLAY."""

    def __init__(
        self,
        *,
        mode,
        guest_display,
        guest_xauthority,
        host_display=None,
        host_xauthority=None,
        tool_name=None,
        tool_path=None,
        poll_interval=0.5,
        max_bytes=MAX_CLIPBOARD_TEXT_BYTES,
        on_event=None,
    ):
        self.mode = mode if mode in CLIPBOARD_MODES else "off"
        self.guest_display = guest_display
        self.guest_xauthority = guest_xauthority
        self.host_display = host_display or os.environ.get("DISPLAY")
        self.host_xauthority = host_xauthority or os.environ.get("XAUTHORITY")
        if tool_name and tool_path:
            self.tool_name, self.tool_path = tool_name, tool_path
        else:
            self.tool_name, self.tool_path = detect_clipboard_tool()
        self.poll_interval = max(0.1, float(poll_interval))
        self.max_bytes = max_bytes
        self.on_event = on_event
        self._stop_event = threading.Event()
        self._thread = None
        self._last_host = None
        self._last_guest = None
        self._writer_procs = {}

    def _emit_event(self, event_key, payload):
        cb = self.on_event
        if callable(cb):
            try:
                cb(event_key, payload)
            except Exception:
                pass

    def _build_env(self, display, xauthority):
        env = os.environ.copy()
        if display:
            env["DISPLAY"] = display
        if xauthority:
            env["XAUTHORITY"] = xauthority
        else:
            env.pop("XAUTHORITY", None)
        return env

    def _terminate_writer(self, display):
        proc = self._writer_procs.pop(display, None)
        if proc is None:
            return
        try:
            if proc.poll() is None:
                proc.terminate()
                try:
                    proc.wait(timeout=0.5)
                except subprocess.TimeoutExpired:
                    proc.kill()
                    proc.wait(timeout=0.5)
        except OSError:
            pass

    def _terminate_all_writers(self):
        for display in list(self._writer_procs.keys()):
            self._terminate_writer(display)

    def _read_text(self, display, xauthority):
        if not display or not self.tool_path:
            return None
        cmd = (
            [self.tool_path, "-selection", "clipboard", "-o"]
            if self.tool_name == "xclip"
            else [self.tool_path, "--clipboard", "--output"]
        )
        try:
            res = subprocess.run(
                cmd,
                capture_output=True,
                timeout=1.0,
                check=False,
                env=self._build_env(display, xauthority),
            )
        except (OSError, subprocess.TimeoutExpired):
            return None
        if res.returncode != 0:
            return None
        original_len = len(res.stdout)
        raw = res.stdout[: self.max_bytes]
        if original_len > self.max_bytes:
            direction = (
                "host→sandbox" if display == self.host_display else "sandbox→host"
            )
            self._emit_event(
                "watchdog_event_clip_truncated",
                {
                    "direction": direction,
                    "original": original_len,
                    "limit": self.max_bytes,
                },
            )
        try:
            return raw.decode(
                "utf-8", errors="ignore" if original_len > self.max_bytes else "strict"
            )
        except UnicodeDecodeError:
            return None

    def _write_text(self, display, xauthority, text):
        if not display or not self.tool_path or text is None:
            return False
        payload = text.encode("utf-8")[: self.max_bytes]
        if self.tool_name == "xclip":
            # Avoid accumulating background xclip selection-owner daemons per display.
            self._terminate_writer(display)
            cmd = [self.tool_path, "-selection", "clipboard", "-i", "-quiet"]
            try:
                proc = subprocess.Popen(
                    cmd,
                    stdin=subprocess.PIPE,
                    stdout=subprocess.DEVNULL,
                    stderr=subprocess.DEVNULL,
                    env=self._build_env(display, xauthority),
                )
                assert proc.stdin is not None
                proc.stdin.write(payload)
                proc.stdin.close()
                self._writer_procs[display] = proc
                return proc.poll() is None or proc.returncode == 0
            except OSError:
                return False
        cmd = [self.tool_path, "--clipboard", "--input"]
        try:
            res = subprocess.run(
                cmd,
                input=payload,
                stdout=subprocess.DEVNULL,
                stderr=subprocess.DEVNULL,
                timeout=1.0,
                check=False,
                env=self._build_env(display, xauthority),
            )
            return res.returncode == 0
        except (OSError, subprocess.TimeoutExpired):
            return False

    def sync_once(self):
        """Run one direction-aware text sync step; returns True if a transfer occurred."""
        if self.mode == "off" or not self.tool_path:
            return False
        transferred = False
        if self.mode in ("host_to_guest", "bidirectional"):
            host_text = self._read_text(self.host_display, self.host_xauthority)
            if host_text is not None and host_text != self._last_host:
                self._last_host = host_text
                if host_text != self._last_guest:
                    if self._write_text(self.guest_display, self.guest_xauthority, host_text):
                        self._last_guest = host_text
                        transferred = True
        if self.mode in ("guest_to_host", "bidirectional"):
            guest_text = self._read_text(self.guest_display, self.guest_xauthority)
            if guest_text is not None and guest_text != self._last_guest:
                self._last_guest = guest_text
                sanitized = sanitize_guest_clipboard_text(guest_text)
                if sanitized != guest_text:
                    self._emit_event(
                        "watchdog_event_clip_sanitized",
                        {"removed": max(1, len(guest_text) - len(sanitized))},
                    )
                if sanitized != self._last_host:
                    if self._write_text(self.host_display, self.host_xauthority, sanitized):
                        self._last_host = sanitized
                        transferred = True
        return transferred

    def _run_loop(self):
        # Prime baseline so pre-existing clipboard contents are not pushed unexpectedly.
        if self.mode in ("host_to_guest", "bidirectional"):
            self._last_host = self._read_text(self.host_display, self.host_xauthority)
        if self.mode in ("guest_to_host", "bidirectional"):
            self._last_guest = self._read_text(self.guest_display, self.guest_xauthority)
        while not self._stop_event.wait(self.poll_interval):
            self.sync_once()

    def start(self):
        if self.mode == "off" or not self.tool_path or not self.host_display or not self.guest_display:
            return False
        if self._thread is not None and self._thread.is_alive():
            return True
        self._stop_event.clear()
        self._thread = threading.Thread(target=self._run_loop, daemon=True)
        self._thread.start()
        return True

    def stop(self):
        self._stop_event.set()
        thread = self._thread
        self._thread = None
        if thread is not None and thread.is_alive():
            thread.join(timeout=1.5)
        self._terminate_all_writers()
