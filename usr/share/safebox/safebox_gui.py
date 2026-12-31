#!/usr/bin/env python3
# -*- coding: utf-8 -*-
"""SafeBox GTK4 and Libadwaita desktop application."""

import collections
import glob
import hashlib
import hmac
import http.client
import json
import os
import platform
import re
import shlex
import shutil
import stat
import subprocess
import tempfile
import threading
import time
import urllib.error
import urllib.request

from safebox_diagnostics import collect_host_portability_hints, run_diagnostics
from safebox_gui_state import (
    fit_resolution_to_workarea,
    ACTIVE_POLL_INTERVAL_SECONDS,
    CLIPBOARD_MODES,
    CLIPBOARD_SIZE_LIMITS,
    DEFAULT_PIDS_MAX,
    FALLBACK_APP_VERSION,
    PIDS_LIMIT_OPTIONS,
    available_memory_mb,
    available_resolutions,
    clamp_stepper_value,
    detect_cgroup_event_deltas,
    detect_clipboard_tool,
    host_timezone_name,
    ram_mb_bounds,
    ram_mb_exceeds_safe_headroom,
    resolution_exceeds_workarea,
    total_memory_mb,
    DEFAULT_PERMISSIONS,
    DESKTOP_ENVIRONMENTS,
    IDLE_POLL_INTERVAL_SECONDS,
    RESOLUTIONS,
    SECURITY_PROFILES,
    SANDBOX_MODES,
    ImportTransferQueue,
    SessionSecurityReportTracker,
    TextClipboardBridge,
    allowed_cpu_count,
    assess_watchdog_health,
    cpu_list_count,
    detect_active_security_profile,
    export_session_report_json,
    export_session_report_pdf,
    format_file_size,
    format_memory_usage,
    get_app_version,
    has_bundled_rootfs_squashfs,
    idle_runtime_fingerprint,
    is_host_desktop_installed,
    load_user_settings,
    next_cpu_sample_state,
    parse_gui_import_args,
    parse_host_mode_status,
    parse_quarantine_summary_counts,
    poll_interval_seconds,
    profile_index_for_state,
    resolve_bin,
    runtime_dir,
    security_profile_settings,
    should_skip_idle_poll,
    save_user_settings,
    translate,
    validate_import_file_candidate,
)


_cpu_list_count = cpu_list_count
_allowed_cpu_count = allowed_cpu_count
get_runtime_dir = runtime_dir
_GTK = None
_ANSI_RE = re.compile(r"\x1b(?:\[[0-?]*[ -/]*[@-~]|\][^\x07]*(?:\x07|\x1b\\))")
_CONTROL_RE = re.compile(r"[\x00-\x08\x0b-\x1f\x7f]")
_MAX_ERROR_LINE_CHARS = 512
_MAX_ENGINE_LOG_BYTES = 64 * 1024

_STYLE_CSS_PATH = os.path.join(
    os.path.dirname(os.path.abspath(__file__)), "style.css"
)
_FALLBACK_APP_CSS = """
@define-color sb_window_bg #F3F5F8;
@define-color sb_card_bg #FFFFFF;
@define-color sb_popover_bg #FFFFFF;
@define-color sb_border #DFE4EC;
@define-color sb_text #1B2430;
window.safebox-main, window.safebox-main.background { background-color: @sb_window_bg; color: @sb_text; }
window.safebox-main popover,
window.safebox-main popover.background {
    background: transparent;
    background-color: transparent;
    box-shadow: none;
}
window.safebox-main popover > contents,
window.safebox-main popover.background > contents {
    background-color: @sb_popover_bg;
    color: @sb_text;
    border-radius: 8px;
}
window.safebox-main popover > arrow,
window.safebox-main popover.background > arrow {
    background-color: @sb_popover_bg;
}
.sb-update-current { color: #1E8E3E; font-weight: 600; }
.sb-update-outdated { color: #C5221F; font-weight: 600; }
window.safebox-main:not(.light) .sb-update-current { color: #3FB950; }
window.safebox-main:not(.light) .sb-update-outdated { color: #F87171; }
"""


def _load_app_css():
    try:
        with open(_STYLE_CSS_PATH, "r", encoding="utf-8") as css_fh:
            return css_fh.read()
    except OSError:
        return _FALLBACK_APP_CSS


APP_CSS = _load_app_css()

_UI_LABELS = {
    "tr": {
        "sidebar_footer_checking": "v{version} · Kontrol ediliyor…",
        "sidebar_footer_up_to_date": "v{version} · Güncel",
        "sidebar_footer_outdated": "v{version} · Güncel değil",
        "sidebar_footer_offline": "v{version} · Çevrimdışı",
        "sidebar_footer_check_failed": "v{version} · Kontrol edilemedi",
        "sidebar_footer_update_tooltip": "Yeni sürüm mevcut: v{latest}",
        "overview_ready_title": "Oturum başlatılmaya hazır",
        "overview_running_title": "Sanal alan çalışıyor",
        "overview_starting_title": "Sanal alan başlatılıyor…",
        "overview_stopping_title": "Sanal alan durduruluyor…",
        "overview_missing_title": "RootFS kurulumu gerekiyor",
        "overview_diagnostics_btn": "Tanılama",
        "overview_summary_profile": "Aktif Profil",
        "overview_summary_resources": "Kaynak Tahsisi",
        "overview_summary_display": "Ekran Yapılandırması",
        "overview_summary_isolation": "Yalıtım ve Maskeleme",
        "overview_mode_windowed": "Pencere Modu",
        "overview_mode_fullscreen": "Tam Ekran",
        "overview_isolation_standard": "Standart Yalıtım",
        "overview_footer": "Son durum: SafeBox v{version} hazır · Ayarlar sol menüdeki ilgili bölümlerden yönetilir.",
        "overview_footer_starting": "Son durum: Sanal alan başlatılıyor…",
        "overview_footer_stopping": "Son durum: Sanal alan durduruluyor…",
        "overview_footer_running": "Son durum: Sanal alan çalışıyor ({details}) · Oturum kapanınca geçici tmpfs verileri silinir.",
        "overview_footer_unresponsive": "Son durum: {detail} · Gerekirse oturumu durdurun.",
        "resources_subtitle": "İşlemci, bellek, süreç ve sanal ekran sınırlarını yapılandırın",
        "resources_group_hardware": "Donanım Kaynakları",
        "resources_group_display": "Sanal Ekran",
        "permissions_subtitle": "Güvenlik profili, ağ erişimi, yalıtım ve dosya paylaşımı",
        "permissions_group_profile": "Güvenlik Profili",
        "permissions_active_profile": "Aktif Profil",
        "permissions_group_isolation": "İzinler ve Yalıtım",
        "console_subtitle": "Oturum günlüğü, sistem tanılama ve komut satırı",
        "settings_subtitle": "Uygulama tercihleri, tema ve varsayılan davranışlar",
        "about_subtitle": "Uygulama bilgileri, sürüm ve kullanılan bileşenler",
        "about_hero_desc": "Güvenli keşif için özel ve yalıtılmış Linux masaüstü",
        "about_version_pill": "Sürüm {version}",
        "about_group_system": "Sistem ve Altyapı",
        "about_row_core": "Çekirdek ve Arayüz",
        "about_val_core": "Rust · Python · GTK4 / Libadwaita",
        "about_row_engine": "Yalıtım Motoru",
        "about_val_engine": "Bubblewrap · fuse-overlayfs",
        "about_row_layers": "Güvenlik Katmanları",
        "about_val_layers": "Seccomp BPF · Landlock · UTC",
        "about_row_target": "Hedef Sistem",
        "about_group_links": "Bağlantılar",
        "about_links_title": "Proje Deposu ve Belgeler",
        "about_release_notes": "Sürüm Notları",
        "about_github": "GitHub",
    },
    "en": {
        "sidebar_footer_checking": "v{version} · Checking…",
        "sidebar_footer_up_to_date": "v{version} · Up to date",
        "sidebar_footer_outdated": "v{version} · Update available",
        "sidebar_footer_offline": "v{version} · Offline",
        "sidebar_footer_check_failed": "v{version} · Check failed",
        "sidebar_footer_update_tooltip": "New version available: v{latest}",
        "overview_ready_title": "Session ready to start",
        "overview_running_title": "Sandbox is running",
        "overview_starting_title": "Starting sandbox…",
        "overview_stopping_title": "Stopping sandbox…",
        "overview_missing_title": "RootFS setup required",
        "overview_diagnostics_btn": "Diagnostics",
        "overview_summary_profile": "Active Profile",
        "overview_summary_resources": "Resource Allocation",
        "overview_summary_display": "Display Configuration",
        "overview_summary_isolation": "Isolation & Masking",
        "overview_mode_windowed": "Windowed",
        "overview_mode_fullscreen": "Fullscreen",
        "overview_isolation_standard": "Standard Isolation",
        "overview_footer": "Status: SafeBox v{version} ready · Manage settings from the sidebar sections.",
        "overview_footer_starting": "Status: Starting sandbox…",
        "overview_footer_stopping": "Status: Stopping sandbox…",
        "overview_footer_running": "Status: Sandbox is running ({details}) · Ephemeral tmpfs data is cleared on exit.",
        "overview_footer_unresponsive": "Status: {detail} · Stop the session if needed.",
        "resources_subtitle": "Configure CPU, memory, process, and virtual display limits",
        "resources_group_hardware": "Hardware Resources",
        "resources_group_display": "Virtual Display",
        "permissions_subtitle": "Security profile, network access, isolation, and file sharing",
        "permissions_group_profile": "Security Profile",
        "permissions_active_profile": "Active Profile",
        "permissions_group_isolation": "Permissions & Isolation",
        "console_subtitle": "Session log, system diagnostics, and command line",
        "settings_subtitle": "Application preferences, theme, and default behaviors",
        "about_subtitle": "Application information, version, and components",
        "about_hero_desc": "A private, isolated Linux desktop for safer exploration",
        "about_version_pill": "Version {version}",
        "about_group_system": "System & Infrastructure",
        "about_row_core": "Core & Interface",
        "about_val_core": "Rust · Python · GTK4 / Libadwaita",
        "about_row_engine": "Isolation Engine",
        "about_val_engine": "Bubblewrap · fuse-overlayfs",
        "about_row_layers": "Security Layers",
        "about_val_layers": "Seccomp BPF · Landlock · UTC",
        "about_row_target": "Target System",
        "about_group_links": "Links",
        "about_links_title": "Project Repository & Docs",
        "about_release_notes": "Release Notes",
        "about_github": "GitHub",
    },
}


def _ui_label(language, key, **kwargs):
    lang_map = _UI_LABELS.get(language, _UI_LABELS["tr"])
    text = lang_map.get(key, _UI_LABELS["en"].get(key, key))
    return text.format(**kwargs) if kwargs else text


def _detect_host_os_name(os_release_path="/etc/os-release"):
    """Return the host operating system name from /etc/os-release or platform fallback."""
    info = {}
    try:
        with open(os_release_path, "r", encoding="utf-8") as fh:
            for raw_line in fh:
                line = raw_line.strip()
                if not line or line.startswith("#") or "=" not in line:
                    continue
                key, value = line.split("=", 1)
                value = value.strip()
                if len(value) >= 2 and value[0] == value[-1] and value[0] in ('"', "'"):
                    value = value[1:-1]
                info[key.strip()] = value
    except OSError:
        info = {}
    if not info and hasattr(platform, "freedesktop_os_release"):
        try:
            info = platform.freedesktop_os_release()
        except OSError:
            info = {}
    pretty = (info.get("PRETTY_NAME") or "").strip()
    if pretty:
        return pretty
    name = (info.get("NAME") or "").strip()
    version_id = (info.get("VERSION_ID") or "").strip()
    if name:
        return f"{name} {version_id}".strip()
    return "Linux"


_GITHUB_RELEASES_API_URL = (
    "https://api.github.com/repos/winexee/safebox/releases/latest"
)
_GITHUB_RELEASES_PAGE_URL = "https://github.com/winexee/safebox/releases/latest"
_GITHUB_DOWNLOAD_URL_PREFIX = (
    "https://github.com/winexee/safebox/releases/download/"
)
_UPDATE_CHECK_INITIAL_DELAY_SECONDS = 3
_UPDATE_CHECK_INTERVAL_SECONDS = 3600
_UPDATE_CHECK_TIMEOUT_SECONDS = 5
_UPDATE_DOWNLOAD_TIMEOUT_SECONDS = 120
_MAX_UPDATE_RESPONSE_BYTES = 512 * 1024
_MAX_SHA256SUMS_BYTES = 256 * 1024
_MAX_MINISIG_BYTES = 16 * 1024
_MAX_DEB_DOWNLOAD_BYTES = 900 * 1024 * 1024
_SEMVER_RE = re.compile(r"^[vV]?(\d+(?:\.\d+)*)")
_SHA256_HEX_RE = re.compile(r"^[0-9a-fA-F]{64}$")
# Trusted developer Ed25519 release public key (minisign format: "RW...").
# Intentionally empty until the project maintainer generates and publishes the
# official release keypair (see docs/SUPPLY_CHAIN.md). Never embed a fake key.
SAFEBOX_RELEASE_PUBKEY = ""
_MINISIGN_PUBKEY_RE = re.compile(r"^RW[A-Za-z0-9+/]{50,64}={0,2}$")


def parse_version_tuple(version_str):
    """Parse a version or tag string like 'v2.6.10' into a numeric tuple (2, 6, 10)."""
    if not isinstance(version_str, str):
        return None
    match = _SEMVER_RE.match(version_str.strip())
    if not match:
        return None
    parts = [int(part) for part in match.group(1).split(".")]
    return tuple(parts) if parts else None


def compare_versions(current_version, latest_version):
    """Compare current and latest version strings numerically.

    Returns 'outdated' if latest > current, 'up_to_date' if latest <= current,
    or 'unknown' if either string cannot be parsed.
    """
    cur = parse_version_tuple(current_version)
    lat = parse_version_tuple(latest_version)
    if cur is None or lat is None:
        return "unknown"
    max_len = max(len(cur), len(lat))
    cur_padded = cur + (0,) * (max_len - len(cur))
    lat_padded = lat + (0,) * (max_len - len(lat))
    return "outdated" if lat_padded > cur_padded else "up_to_date"


def fetch_latest_release_info(
    timeout=_UPDATE_CHECK_TIMEOUT_SECONDS, repo_dir=None
):
    """Return (latest_version, failure_kind) via GitHub API with non-interactive git fallback.

    `failure_kind` is None on success, 'check_failed' on HTTP/API/JSON errors, or
    'offline' when neither GitHub nor the git remote could be reached.
    """
    api_failure = "offline"
    try:
        req = urllib.request.Request(
            _GITHUB_RELEASES_API_URL,
            headers={
                "Accept": "application/vnd.github+json",
                "User-Agent": "SafeBox",
            },
        )
        with urllib.request.urlopen(req, timeout=timeout) as resp:
            status_code = getattr(resp, "status", 200)
            if status_code == 200:
                raw_bytes = resp.read(_MAX_UPDATE_RESPONSE_BYTES)
                payload = json.loads(raw_bytes.decode("utf-8", errors="replace"))
                tag = payload.get("tag_name") if isinstance(payload, dict) else None
                if isinstance(tag, str) and parse_version_tuple(tag) is not None:
                    return tag.strip().lstrip("vV"), None
                api_failure = "check_failed"
            else:
                api_failure = "check_failed"
    except urllib.error.HTTPError:
        api_failure = "check_failed"
    except (http.client.HTTPException, ValueError):
        api_failure = "check_failed"
    except (urllib.error.URLError, TimeoutError, OSError):
        api_failure = "offline"

    # Read-only, strictly non-interactive fallback: git ls-remote --tags origin
    candidate_dir = repo_dir or os.path.abspath(
        os.path.join(os.path.dirname(os.path.abspath(__file__)), "..", "..", "..")
    )
    if os.path.isdir(os.path.join(candidate_dir, ".git")) and shutil.which("git"):
        git_env = os.environ.copy()
        git_env["GIT_TERMINAL_PROMPT"] = "0"
        git_env["GIT_SSH_COMMAND"] = "ssh -oBatchMode=yes"
        try:
            res = subprocess.run(
                ["git", "-C", candidate_dir, "ls-remote", "--tags", "origin"],
                stdin=subprocess.DEVNULL,
                capture_output=True,
                text=True,
                timeout=timeout,
                check=False,
                env=git_env,
            )
            if res.returncode == 0:
                best_tuple = None
                best_ver = None
                for line in res.stdout.splitlines():
                    parts = line.split()
                    if len(parts) < 2:
                        continue
                    ref = parts[1]
                    if not ref.startswith("refs/tags/") or ref.endswith("^{}"):
                        continue
                    tag_name = ref[len("refs/tags/") :]
                    parsed = parse_version_tuple(tag_name)
                    if parsed is not None and (best_tuple is None or parsed > best_tuple):
                        best_tuple = parsed
                        best_ver = tag_name.lstrip("vV")
                if best_ver:
                    return best_ver, None
        except (OSError, subprocess.TimeoutExpired):
            pass
    return None, api_failure


def fetch_latest_release_version(
    timeout=_UPDATE_CHECK_TIMEOUT_SECONDS, repo_dir=None
):
    """Fetch the latest SafeBox release tag via GitHub API, with read-only git fallback."""
    version, _failure = fetch_latest_release_info(timeout=timeout, repo_dir=repo_dir)
    return version


def _parse_os_release_dict(os_release_path="/etc/os-release"):
    info = {}
    try:
        with open(os_release_path, "r", encoding="utf-8") as fh:
            for raw_line in fh:
                line = raw_line.strip()
                if not line or line.startswith("#") or "=" not in line:
                    continue
                key, value = line.split("=", 1)
                value = value.strip()
                if len(value) >= 2 and value[0] == value[-1] and value[0] in ('"', "'"):
                    value = value[1:-1]
                info[key.strip()] = value
    except OSError:
        info = {}
    return info


def match_deb_distro_target(os_release_path="/etc/os-release", arch=None):
    """Map /etc/os-release and machine architecture to a published .deb matrix target.

    Returns one of 'pardus23', 'debian12', 'debian13', 'ubuntu24.04', or None.
    """
    machine = (arch or platform.machine() or "").strip().lower()
    if machine not in ("x86_64", "amd64"):
        return None
    info = _parse_os_release_dict(os_release_path=os_release_path)
    distro_id = (info.get("ID") or "").strip().lower()
    version_id = (info.get("VERSION_ID") or "").strip()
    codename = (info.get("VERSION_CODENAME") or "").strip().lower()
    major_match = re.match(r"^(\d+)", version_id)
    major = int(major_match.group(1)) if major_match else None

    if distro_id == "pardus":
        if major == 23 or codename == "yirmiuc":
            return "pardus23"
        if (major is not None and major >= 25) or codename == "yirmibes":
            return "debian13"
        return None
    if distro_id == "debian":
        if major == 12 or codename == "bookworm":
            return "debian12"
        if (major is not None and major >= 13) or codename in ("trixie", "forky", "sid"):
            return "debian13"
        return None
    if distro_id == "ubuntu":
        if major is not None and major >= 24:
            return "ubuntu24.04"
        return None
    return None


def _detect_install_method(
    app_file=None,
    environ=None,
    run_fn=subprocess.run,
):
    """Return (kind, detail) where kind is 'snap', 'git', 'deb', or 'other'."""
    env = os.environ if environ is None else environ
    if env.get("SNAP"):
        return "snap", env.get("SNAP")

    resolved_file = os.path.realpath(app_file or __file__)
    cur = os.path.dirname(resolved_file)
    for _ in range(8):
        if os.path.exists(os.path.join(cur, ".git")):
            return "git", cur
        parent = os.path.dirname(cur)
        if parent == cur:
            break
        cur = parent

    app_dir = os.path.dirname(resolved_file)
    if app_dir == "/usr/share/safebox" or app_dir.startswith("/usr/share/safebox/"):
        try:
            res = run_fn(
                ["dpkg", "-s", "safebox"],
                stdin=subprocess.DEVNULL,
                capture_output=True,
                text=True,
                timeout=5,
                check=False,
            )
            if res.returncode == 0 and "Status: install ok installed" in (res.stdout or ""):
                return "deb", "/usr/share/safebox"
        except (OSError, subprocess.TimeoutExpired):
            pass

    return "other", app_dir


def is_trusted_github_release_asset_url(url):
    """Allow only official HTTPS GitHub release download URLs for winexee/safebox."""
    return (
        isinstance(url, str)
        and url.startswith(_GITHUB_DOWNLOAD_URL_PREFIX)
        and len(url) > len(_GITHUB_DOWNLOAD_URL_PREFIX)
        and not any(ch.isspace() for ch in url)
    )


def parse_sha256sums_for_asset(sums_text, asset_name):
    """Extract the 64-hex SHA-256 digest for exact `asset_name` from SHA256SUMS.txt."""
    if not isinstance(sums_text, str) or not asset_name:
        return None
    for raw_line in sums_text.splitlines():
        line = raw_line.strip()
        if not line or line.startswith("#"):
            continue
        parts = line.split(None, 1)
        if len(parts) != 2:
            continue
        digest, raw_target = parts[0].strip(), parts[1].strip()
        if raw_target.startswith("*"):
            raw_target = raw_target[1:]
        if raw_target.startswith("./"):
            raw_target = raw_target[2:]
        if raw_target == asset_name and _SHA256_HEX_RE.match(digest):
            return digest.lower()
    return None


def verify_file_sha256(file_path, expected_hex):
    """Verify file SHA-256 against expected_hex in constant time via hmac.compare_digest."""
    if not isinstance(expected_hex, str) or not _SHA256_HEX_RE.match(expected_hex.strip()):
        return False
    hasher = hashlib.sha256()
    with open(file_path, "rb") as fh:
        while True:
            chunk = fh.read(65536)
            if not chunk:
                break
            hasher.update(chunk)
    return hmac.compare_digest(hasher.hexdigest().lower(), expected_hex.strip().lower())


def get_trusted_release_pubkey(override=None):
    """Return a validated minisign Ed25519 public key or None when unconfigured."""
    raw = SAFEBOX_RELEASE_PUBKEY if override is None else override
    if not isinstance(raw, str):
        return None
    cleaned = raw.strip()
    if not cleaned or not _MINISIGN_PUBKEY_RE.match(cleaned):
        return None
    return cleaned


def get_signature_verification_readiness(pubkey=None, which=None):
    """Return (status_code, valid_pubkey, minisign_path) for Ed25519 verification."""
    key = get_trusted_release_pubkey(pubkey)
    if not key:
        return "pubkey_unconfigured", None, None
    which_fn = shutil.which if which is None else which
    minisign_bin = which_fn("minisign") if callable(which_fn) else None
    if not minisign_bin:
        return "minisign_missing", key, None
    return "ready", key, minisign_bin


def verify_minisign_signature(
    file_path,
    sig_path,
    *,
    pubkey=None,
    which=None,
    runner=None,
):
    """Verify a minisign Ed25519 signature fail-closed using shell=False.

    Returns `(ok: bool, status_code: str, detail: str)`.
    """
    readiness, key, minisign_bin = get_signature_verification_readiness(
        pubkey=pubkey, which=which
    )
    if readiness != "ready":
        return False, readiness, readiness
    if not file_path or not sig_path:
        return False, "sig_missing", "missing file or signature path"
    try:
        sig_st = os.lstat(sig_path)
        if stat.S_ISLNK(sig_st.st_mode) or not stat.S_ISREG(sig_st.st_mode):
            return False, "sig_missing", "signature is not a regular file"
        if sig_st.st_size <= 0 or sig_st.st_size > _MAX_MINISIG_BYTES:
            return False, "invalid_signature", "signature size out of bounds"
        file_st = os.lstat(file_path)
        if stat.S_ISLNK(file_st.st_mode) or not stat.S_ISREG(file_st.st_mode):
            return False, "invalid_signature", "target is not a regular file"
    except OSError as exc:
        return False, "sig_missing", safe_display_text(exc, max_chars=160)

    run_fn = subprocess.run if runner is None else runner
    try:
        res = run_fn(
            [minisign_bin, "-V", "-P", key, "-m", file_path, "-x", sig_path],
            stdin=subprocess.DEVNULL,
            capture_output=True,
            text=True,
            timeout=30,
            check=False,
        )
    except (OSError, subprocess.TimeoutExpired) as exc:
        return False, "invalid_signature", safe_display_text(exc, max_chars=200)

    if getattr(res, "returncode", 1) == 0:
        return True, "verified", ""
    detail = safe_display_text(
        ((getattr(res, "stderr", "") or "") + " " + (getattr(res, "stdout", "") or "")).strip()
        or f"exit code {getattr(res, 'returncode', 1)}",
        max_chars=200,
    )
    return False, "invalid_signature", detail


def fetch_latest_release_manifest(timeout=15):
    """Fetch and parse GitHub /releases/latest JSON with 512 KiB cap and HTTPException safety.

    Returns (version_str, assets_url_map, error_detail).
    """
    req = urllib.request.Request(
        _GITHUB_RELEASES_API_URL,
        headers={
            "Accept": "application/vnd.github+json",
            "User-Agent": "SafeBox",
        },
    )
    try:
        with urllib.request.urlopen(req, timeout=timeout) as resp:
            status_code = getattr(resp, "status", 200)
            if status_code != 200:
                return None, None, f"HTTP {status_code}"
            raw_bytes = resp.read(_MAX_UPDATE_RESPONSE_BYTES + 1)
            if len(raw_bytes) > _MAX_UPDATE_RESPONSE_BYTES:
                return None, None, "GitHub API response exceeded 512 KiB limit"
            payload = json.loads(raw_bytes.decode("utf-8", errors="replace"))
    except urllib.error.HTTPError as exc:
        return None, None, f"HTTP {exc.code}"
    except (http.client.HTTPException, ValueError, urllib.error.URLError, TimeoutError, OSError) as exc:
        return None, None, safe_display_text(exc, max_chars=240)

    if not isinstance(payload, dict):
        return None, None, "Invalid JSON payload"
    tag = payload.get("tag_name")
    if not isinstance(tag, str) or parse_version_tuple(tag) is None:
        return None, None, "Invalid or missing tag_name"
    assets_raw = payload.get("assets")
    assets = {}
    if isinstance(assets_raw, list):
        for item in assets_raw:
            if not isinstance(item, dict):
                continue
            name = item.get("name")
            dl_url = item.get("browser_download_url")
            if isinstance(name, str) and name and isinstance(dl_url, str) and dl_url:
                assets[name] = dl_url
    return tag.strip().lstrip("vV"), assets, None


def _download_bounded_url(url, dest_path, max_bytes, timeout=_UPDATE_DOWNLOAD_TIMEOUT_SECONDS):
    """Download a validated HTTPS release asset to dest_path enforcing max_bytes."""
    if not is_trusted_github_release_asset_url(url):
        raise ValueError(f"Untrusted release URL: {url}")
    req = urllib.request.Request(url, headers={"User-Agent": "SafeBox"})
    total = 0
    with urllib.request.urlopen(req, timeout=timeout) as resp:
        status_code = getattr(resp, "status", 200)
        if status_code != 200:
            raise OSError(f"HTTP {status_code}")
        with open(dest_path, "wb") as out_fh:
            while True:
                chunk = resp.read(65536)
                if not chunk:
                    break
                total += len(chunk)
                if total > max_bytes:
                    raise ValueError(f"Download exceeded size limit ({max_bytes} bytes)")
                out_fh.write(chunk)


def collect_health_diagnostics(
    gui_version,
    language="tr",
    status_data=None,
    resolve_bin_fn=resolve_bin,
    which_fn=shutil.which,
    settings_path=None,
    engine_log_path=None,
):
    """Run a comprehensive read-only health scan and return (lines, ok, warn, err, first_fix)."""
    tr = language == "tr"
    lines = []
    ok_count = 0
    warn_count = 0
    err_count = 0
    first_fix = None

    def add_info(msg):
        prefix = "[BİLGİ]" if tr else "[INFO]"
        lines.append((f"{prefix} {msg}", False))

    def add_ok(msg):
        nonlocal ok_count
        ok_count += 1
        lines.append((f"[OK] {msg}", False))

    def add_warn(msg):
        nonlocal warn_count
        warn_count += 1
        prefix = "[UYARI]" if tr else "[WARN]"
        lines.append((f"{prefix} {msg}", False))

    def add_err(msg, fix=None):
        nonlocal err_count, first_fix
        err_count += 1
        if fix and first_fix is None:
            first_fix = fix
        prefix = "[HATA]" if tr else "[ERROR]"
        lines.append((f"{prefix} {msg}", True))

    add_info(
        f"SafeBox sağlık taraması başlatılıyor (GUI v{gui_version})..."
        if tr
        else f"Starting SafeBox health scan (GUI v{gui_version})..."
    )

    # 1. Core binary path, version match, and --ram-mb support
    core_bin = resolve_bin_fn("safebox-core")
    if not core_bin or not os.path.isfile(core_bin) or not os.access(core_bin, os.X_OK):
        fix = "cargo build --release"
        add_err(
            (
                f"safebox-core ikilisi bulunamadı veya çalıştırılamıyor: {core_bin} (Çözüm: {fix})"
                if tr
                else f"safebox-core binary missing or not executable: {core_bin} (Fix: {fix})"
            ),
            fix=fix,
        )
    else:
        core_ver = None
        has_ram_mb = False
        try:
            ver_res = subprocess.run(
                [core_bin, "--version"],
                capture_output=True,
                text=True,
                timeout=3,
                check=False,
            )
            ver_out = (ver_res.stdout or ver_res.stderr or "").strip()
            ver_match = re.search(r"(\d+\.\d+(?:\.\d+)*)", ver_out)
            if ver_match:
                core_ver = ver_match.group(1)
        except (OSError, subprocess.TimeoutExpired):
            core_ver = None

        try:
            help_res = subprocess.run(
                [core_bin, "--help"],
                capture_output=True,
                text=True,
                timeout=3,
                check=False,
            )
            help_out = (help_res.stdout or "") + "\n" + (help_res.stderr or "")
            has_ram_mb = "--ram-mb" in help_out
        except (OSError, subprocess.TimeoutExpired):
            has_ram_mb = False

        if core_ver != gui_version or not has_ram_mb:
            fix = "cargo build --release"
            detail_parts = []
            if core_ver != gui_version:
                detail_parts.append(
                    f"sürüm uyuşmuyor (bulunan: {core_ver or 'bilinmiyor'}, beklenen: {gui_version})"
                    if tr
                    else f"version mismatch (found: {core_ver or 'unknown'}, expected: {gui_version})"
                )
            if not has_ram_mb:
                detail_parts.append(
                    "--ram-mb bayrağı desteklenmiyor"
                    if tr
                    else "--ram-mb flag not supported"
                )
            add_err(
                (
                    f"safebox-core ({core_bin}): {', '.join(detail_parts)}. Çözüm: {fix}"
                    if tr
                    else f"safebox-core ({core_bin}): {', '.join(detail_parts)}. Fix: {fix}"
                ),
                fix=fix,
            )
        else:
            add_ok(
                f"safebox-core uyumlu: v{core_ver} ({core_bin}, --ram-mb destekli)"
                if tr
                else f"safebox-core compatible: v{core_ver} ({core_bin}, --ram-mb supported)"
            )

    # 2. Critical system tools on PATH
    required_tools = (
        ("bwrap", True, "sudo apt install bubblewrap"),
        ("Xephyr", True, "sudo apt install xserver-xephyr"),
        ("systemd-run", True, "systemd"),
        ("taskset", True, "sudo apt install util-linux"),
        ("dbus-daemon", True, "sudo apt install dbus"),
        ("dbus-run-session", True, "sudo apt install dbus-user-session"),
        ("fuse-overlayfs", False, "sudo apt install fuse-overlayfs"),
    )
    found_tools = []
    for tool_name, is_critical, pkg_hint in required_tools:
        tool_path = which_fn(tool_name)
        if tool_path and os.access(tool_path, os.X_OK):
            if tool_name == "bwrap":
                try:
                    if (os.lstat(tool_path).st_mode & 0o4000) != 0 or (
                        os.stat(tool_path).st_mode & 0o4000
                    ) != 0:
                        fix = "sudo chmod u-s " + tool_path
                        add_err(
                            (
                                f"setuid-root bwrap ikilisi güvenlik nedeniyle reddedilir: {tool_path}"
                                if tr
                                else f"setuid-root bwrap binary is rejected for security: {tool_path}"
                            ),
                            fix=fix,
                        )
                        continue
                except OSError:
                    pass
            found_tools.append(tool_name)
        elif is_critical:
            add_err(
                (
                    f"Gerekli sistem aracı eksik: {tool_name} (Çözüm: {pkg_hint})"
                    if tr
                    else f"Missing required system tool: {tool_name} (Fix: {pkg_hint})"
                ),
                fix=pkg_hint,
            )
        else:
            add_warn(
                f"İsteğe bağlı araç eksik: {tool_name} — OverlayFS için önerilir ({pkg_hint})"
                if tr
                else f"Optional tool missing: {tool_name} — recommended for OverlayFS ({pkg_hint})"
            )
    if not (which_fn("squashfuse") or which_fn("unsquashfs")):
        add_warn(
            "Ne squashfuse ne de unsquashfs bulundu — gömülü SquashFS RootFS için önerilir (sudo apt install squashfuse squashfs-tools)"
            if tr
            else "Neither squashfuse nor unsquashfs found — recommended for bundled SquashFS RootFS (sudo apt install squashfuse squashfs-tools)"
        )
    if found_tools:
        add_ok(
            f"Sistem araçları hazır: {', '.join(found_tools)}"
            if tr
            else f"System tools ready: {', '.join(found_tools)}"
        )

    # 3. Kernel / device permissions (/dev/fuse & user namespaces)
    if os.path.exists("/dev/fuse"):
        if os.access("/dev/fuse", os.R_OK | os.W_OK):
            add_ok(
                "/dev/fuse erişilebilir (okuma/yazma)"
                if tr
                else "/dev/fuse accessible (read/write)"
            )
        else:
            add_warn(
                "/dev/fuse mevcut ancak yazma izni kısıtlı (fuse grubunu/izinlerini kontrol edin)"
                if tr
                else "/dev/fuse exists but write permission is restricted (check fuse permissions)"
            )
    else:
        add_warn(
            "/dev/fuse bulunamadı; FUSE/OverlayFS bağlamaları sınırlı olabilir"
            if tr
            else "/dev/fuse not found; FUSE/OverlayFS mounts may be limited"
        )

    portability_hints = collect_host_portability_hints(
        language=language, which=which_fn
    )
    if portability_hints:
        for hint in portability_hints:
            cleaned = hint.lstrip("⚠ ").strip()
            add_warn(cleaned)
    else:
        add_ok(
            "Çekirdek kullanıcı ad alanı (userns) ve taşınabilirlik kontrolleri temiz"
            if tr
            else "Kernel user namespace and portability checks passed"
        )

    # 4. RootFS and settings.json integrity
    rootfs_path = (
        status_data.get("rootfs_path")
        if isinstance(status_data, dict) and status_data.get("rootfs_path")
        else "/var/lib/safebox/rootfs"
    )
    rootfs_ok_flag = (
        status_data.get("rootfs_ok") if isinstance(status_data, dict) else None
    )
    if rootfs_ok_flag is True:
        add_ok(
            f"RootFS hazır: {rootfs_path}"
            if tr
            else f"RootFS ready: {rootfs_path}"
        )
    elif rootfs_ok_flag is False:
        fix = "sudo safebox-setup --yes"
        if os.path.lexists(rootfs_path):
            add_warn(
                f"RootFS eksik veya bozuk ({rootfs_path}); yeniden kurulum gerekir ({fix})"
                if tr
                else f"RootFS is incomplete or corrupted ({rootfs_path}); run {fix} to repair"
            )
        else:
            add_warn(
                f"RootFS dizini bulunamadı ({rootfs_path}); Tam İzole RootFS için kurulum gerekir ({fix})"
                if tr
                else f"RootFS directory not found ({rootfs_path}); run {fix} for Isolated RootFS"
            )
    elif (
        os.path.isdir(rootfs_path)
        and os.path.isfile(os.path.join(rootfs_path, ".safebox-rootfs-complete"))
        and (
            os.path.isfile(os.path.join(rootfs_path, "usr/bin/xfce4-session"))
            or os.path.isfile(os.path.join(rootfs_path, "usr/bin/startxfce4"))
        )
    ):
        add_ok(
            f"RootFS hazır: {rootfs_path}"
            if tr
            else f"RootFS ready: {rootfs_path}"
        )
    elif has_bundled_rootfs_squashfs():
        add_ok(
            "Gömülü RootFS SquashFS imajı mevcut"
            if tr
            else "Bundled RootFS SquashFS image available"
        )
    else:
        fix = "sudo safebox-setup --yes"
        add_warn(
            f"RootFS dizini bulunamadı ({rootfs_path}); Tam İzole RootFS için kurulum gerekir ({fix})"
            if tr
            else f"RootFS directory not found ({rootfs_path}); run {fix} for Isolated RootFS"
        )

    cfg_path = settings_path or os.path.join(
        os.environ.get("XDG_CONFIG_HOME") or os.path.expanduser("~/.config"),
        "safebox",
        "settings.json",
    )
    if not os.path.exists(cfg_path):
        add_ok(
            f"Yapılandırma dosyası henüz oluşturulmadı (varsayılanlar kullanılıyor): {cfg_path}"
            if tr
            else f"Settings file not yet created (using defaults): {cfg_path}"
        )
    else:
        try:
            with open(cfg_path, "r", encoding="utf-8") as sf:
                cfg_data = json.load(sf)
            if not isinstance(cfg_data, dict):
                raise ValueError("JSON root is not an object")
            stale_paths = []
            for key, val in cfg_data.items():
                if isinstance(val, str) and (
                    val.startswith("/") or val.startswith("~/")
                ):
                    expanded = os.path.expanduser(val)
                    if not os.path.exists(expanded):
                        stale_paths.append(f"{key}={val}")
            if stale_paths:
                add_warn(
                    (
                        f"settings.json içinde mevcut olmayan yol bulundu: {', '.join(stale_paths)}"
                        if tr
                        else f"Missing path(s) found in settings.json: {', '.join(stale_paths)}"
                    )
                )
            else:
                add_ok(
                    f"Yapılandırma geçerli JSON: {cfg_path}"
                    if tr
                    else f"Configuration is valid JSON: {cfg_path}"
                )
        except (OSError, ValueError) as exc:
            fix = f"mv {cfg_path} {cfg_path}.bak"
            add_err(
                (
                    f"settings.json okunamadı veya bozuk ({cfg_path}): {safe_display_text(exc)}"
                    if tr
                    else f"settings.json unreadable or invalid ({cfg_path}): {safe_display_text(exc)}"
                ),
                fix=fix,
            )

    # 5. Previous engine log error summary (strictly read-only, O_NOFOLLOW | O_NONBLOCK)
    log_path = engine_log_path or os.path.expanduser(
        "~/.local/share/safebox/safebox-engine.log"
    )
    if os.path.lexists(log_path):
        recent_lines, read_err = read_recent_engine_log(log_path)
        if read_err:
            add_warn(
                f"Motor günlüğü okunamadı ({log_path}): {read_err}"
                if tr
                else f"Could not read engine log ({log_path}): {read_err}"
            )
        else:
            err_entries = [
                safe_display_text(ln, max_chars=200)
                for ln in recent_lines
                if any(
                    marker in ln.lower()
                    for marker in ("[hata]", "[error]", "bwrap:", "failed to exec")
                )
            ]
            if err_entries:
                sample = " | ".join(err_entries[-3:])
                add_warn(
                    f"Önceki motor günlüğünde {len(err_entries)} hata kaydı var ({log_path}): {sample}"
                    if tr
                    else f"Previous engine log contains {len(err_entries)} error(s) ({log_path}): {sample}"
                )
            else:
                add_ok(
                    f"Son motor günlüğü temiz ({log_path})"
                    if tr
                    else f"Recent engine log is clean ({log_path})"
                )
    else:
        add_ok(
            "Önceki motor günlüğü kaydı bulunmuyor"
            if tr
            else "No previous engine log entries"
        )

    # 6. Summary line
    summary = (
        f"Tanılama tamamlandı: {ok_count} başarılı, {warn_count} uyarı, {err_count} hata."
        if tr
        else f"Diagnostics complete: {ok_count} passed, {warn_count} warnings, {err_count} errors."
    )
    if err_count > 0 and first_fix:
        summary += (
            f" Önerilen ilk adım: {first_fix}"
            if tr
            else f" Recommended first step: {first_fix}"
        )
    add_info(summary)
    return lines, ok_count, warn_count, err_count, first_fix


def _make_tree_owner_rwx(root_dir):
    """Ensure 0700 on owned non-symlink directories (e.g. kernel OverlayFS 000 work/work)."""
    try:
        st = os.lstat(root_dir)
    except OSError:
        return
    if stat.S_ISLNK(st.st_mode) or not stat.S_ISDIR(st.st_mode):
        return
    try:
        os.chmod(root_dir, (st.st_mode & 0o777) | 0o700)
        entries = os.listdir(root_dir)
    except OSError:
        return
    for name in entries:
        _make_tree_owner_rwx(os.path.join(root_dir, name))


def _purge_safebox_cache(base_dir):
    """Safely remove mock_*, overlay-session, and extracted RootFS caches without following symlinks."""
    if os.path.islink(base_dir):
        raise OSError(f"Refusing to purge symlinked cache directory: {base_dir}")
    targets = list(glob.glob(os.path.join(base_dir, "mock_*")))
    for extra in ("rootfs-extracted", ".rootfs-extracted.tmp", "overlay-session"):
        candidate = os.path.join(base_dir, extra)
        if os.path.lexists(candidate):
            targets.append(candidate)
    for target in targets:
        if os.path.islink(target):
            os.unlink(target)
        elif os.path.isdir(target):
            _make_tree_owner_rwx(target)
            shutil.rmtree(target)
        else:
            os.remove(target)
    return len(targets)


def is_error_log_line(message, is_error=False):
    """Return whether a console line should use the error color."""
    stripped = str(message).lstrip()
    if stripped.startswith(("[INFO]", "[BİLGİ]", "[WARN]", "[UYARI]", "[MİSAFİR]")):
        return False
    return bool(is_error) or stripped.startswith(
        ("[HATA]", "[ERROR]", "[STDERR]", "✗")
    )


def safe_display_text(value, max_chars=_MAX_ERROR_LINE_CHARS):
    """Strip terminal controls and bound untrusted process output for display."""
    text = _CONTROL_RE.sub("", _ANSI_RE.sub("", str(value))).strip()
    if len(text) > max_chars:
        return text[: max_chars - 1] + "…"
    return text


def is_non_cgroup_exit_107(recent_lines):
    """Return True when exit 107 output reflects an in-sandbox error rather than cgroup/systemd-run."""
    if not recent_lines:
        return False
    recent_lower = "\n".join(recent_lines).lower()
    if (
        "cgroup/systemd-run" in recent_lower
        or "systemd-run: failed to connect to bus" in recent_lower
        or "systemd-run: failed to start transient scope" in recent_lower
        or "gerekli sistem aracı bulunamadı: systemd-run" in recent_lower
    ):
        if "bu hata cgroup v2 / systemd-run kaynaklı değildir" not in recent_lower:
            return False
    filtered = [
        ln.lower()
        for ln in recent_lines
        if "systemd-run: failed to connect to bus" not in ln.lower()
        and "systemd-run: failed to start transient scope" not in ln.lower()
    ]
    joined = "\n".join(filtered)
    return any(
        marker in joined
        for marker in (
            "apparmor",
            "bwrap:",
            "required d-bus tool is missing",
            "gerekli d-bus aracı bulunamadı",
            "sistem d-bus başlatılamadı",
            "system d-bus could not start",
            "desktop session",
            "masaüstü oturumu",
            'panel "',
            "paneli başlatma",
        )
    )


def read_recent_engine_log(path, max_bytes=_MAX_ENGINE_LOG_BYTES):
    """Read only the tail of the current engine log without following symlinks or blocking on FIFOs."""
    open_flags = (
        os.O_RDONLY
        | getattr(os, "O_NONBLOCK", 0)
        | getattr(os, "O_NOFOLLOW", 0)
    )
    fd = None
    try:
        st_pre = os.lstat(path)
        if not stat.S_ISREG(st_pre.st_mode):
            return [], f"Unsafe engine log file type: {safe_display_text(path)}"
        if st_pre.st_uid != os.getuid():
            return [], f"Engine log owner mismatch: {safe_display_text(path)}"
        fd = os.open(path, open_flags)
        st = os.fstat(fd)
        if not stat.S_ISREG(st.st_mode):
            return [], f"Unsafe engine log file type: {safe_display_text(path)}"
        if st.st_uid != os.getuid():
            return [], f"Engine log owner mismatch: {safe_display_text(path)}"
        end = os.lseek(fd, 0, os.SEEK_END)
        start = max(0, end - max_bytes)
        os.lseek(fd, start, os.SEEK_SET)
        chunks = []
        remaining = max_bytes
        while remaining > 0:
            chunk = os.read(fd, min(65536, remaining))
            if not chunk:
                break
            chunks.append(chunk)
            remaining -= len(chunk)
        content = b"".join(chunks)
        if start:
            content = content.split(b"\n", 1)[-1]
        lines = content.decode("utf-8", errors="replace").splitlines()
        last_session_idx = 0
        for idx, line in enumerate(lines):
            if line.startswith("=== ["):
                last_session_idx = idx
        return lines[last_session_idx:], None
    except OSError as error:
        return [], safe_display_text(error)
    finally:
        if fd is not None:
            try:
                os.close(fd)
            except OSError:
                pass


class _CompatSwitchRow:
    """Libadwaita 1.2-compatible switch row backed by Adw.ActionRow + Gtk.Switch."""

    def __init__(self, row, switch):
        self._row = row
        self._switch = switch

    def get_active(self):
        return self._switch.get_active()

    def set_active(self, active):
        self._switch.set_active(bool(active))

    def get_sensitive(self):
        return self._row.get_sensitive()

    def set_sensitive(self, sensitive):
        self._row.set_sensitive(bool(sensitive))
        self._switch.set_sensitive(bool(sensitive))

    def set_title(self, title):
        self._row.set_title(title)

    def set_subtitle(self, subtitle):
        self._row.set_subtitle(subtitle)

    def add_suffix(self, widget):
        self._row.add_suffix(widget)

    def connect(self, signal, callback, *args):
        if signal == "notify::active":
            return self._switch.connect(signal, callback, *args)
        return self._row.connect(signal, callback, *args)


class _CenteredStepper:
    """Reusable GTK4 linked [-][centered numeric entry][+] stepper widget."""

    def __init__(
        self,
        Gtk,
        *,
        min_val,
        max_val,
        step,
        value,
        width_chars=4,
        unit_label=None,
        on_change=None,
    ):
        self.Gtk = Gtk
        self.min_val = int(min_val)
        self.max_val = max(self.min_val, int(max_val))
        self.step = max(1, int(step))
        self._value = max(self.min_val, min(self.max_val, int(value)))
        self._on_change = on_change
        self._syncing = False

        self.widget = Gtk.Box(orientation=Gtk.Orientation.HORIZONTAL, spacing=6)
        self.widget.set_valign(Gtk.Align.CENTER)

        self.linked_box = Gtk.Box(orientation=Gtk.Orientation.HORIZONTAL, spacing=0)
        self.linked_box.add_css_class("linked")
        self.linked_box.add_css_class("stepper-box")
        self.linked_box.set_valign(Gtk.Align.CENTER)

        self.btn_minus = Gtk.Button(label="−")
        self.btn_minus.connect("clicked", lambda _b: self._step_by(-self.step))

        self.entry = Gtk.Entry()
        self.entry.set_alignment(0.5)
        self.entry.set_width_chars(width_chars)
        self.entry.set_max_width_chars(width_chars + 1)
        self.entry.set_input_purpose(Gtk.InputPurpose.DIGITS)
        self.entry.set_text(str(self._value))
        self.entry.connect("changed", self._on_entry_changed)
        self.entry.connect("activate", self._on_entry_commit)

        focus_ctrl = Gtk.EventControllerFocus()
        focus_ctrl.connect("leave", self._on_entry_commit)
        self.entry.add_controller(focus_ctrl)

        self.btn_plus = Gtk.Button(label="+")
        self.btn_plus.connect("clicked", lambda _b: self._step_by(self.step))

        self.linked_box.append(self.btn_minus)
        self.linked_box.append(self.entry)
        self.linked_box.append(self.btn_plus)
        self.widget.append(self.linked_box)

        self.unit_widget = None
        if unit_label:
            self.unit_widget = Gtk.Label(label=unit_label)
            self.unit_widget.add_css_class("muted")
            self.unit_widget.set_valign(Gtk.Align.CENTER)
            self.widget.append(self.unit_widget)

        self._update_button_sensitivity()

    def _update_button_sensitivity(self):
        self.btn_minus.set_sensitive(self._value > self.min_val)
        self.btn_plus.set_sensitive(self._value < self.max_val)

    def _on_entry_changed(self, entry):
        if self._syncing:
            return
        text = entry.get_text()
        digits = "".join(ch for ch in text if ch.isascii() and ch.isdigit())
        if digits != text:
            self._syncing = True
            try:
                entry.set_text(digits)
                entry.set_position(len(digits))
            finally:
                self._syncing = False

    def _on_entry_commit(self, *_args):
        if self._syncing:
            return
        new_val, status = clamp_stepper_value(
            self.entry.get_text(), self.min_val, self.max_val, self._value
        )
        changed = new_val != self._value
        self._value = new_val
        self._syncing = True
        try:
            self.entry.set_text(str(self._value))
        finally:
            self._syncing = False
        self._update_button_sensitivity()
        if (changed or status is not None) and self._on_change is not None:
            self._on_change(self._value, status)

    def _step_by(self, delta):
        target = max(self.min_val, min(self.max_val, self._value + delta))
        if target == self._value:
            self._update_button_sensitivity()
            return
        self._value = target
        self._syncing = True
        try:
            self.entry.set_text(str(self._value))
        finally:
            self._syncing = False
        self._update_button_sensitivity()
        if self._on_change is not None:
            self._on_change(self._value, None)

    def get_value(self):
        return self._value

    def set_value(self, value, notify=False):
        clamped = max(self.min_val, min(self.max_val, int(value)))
        self._value = clamped
        self._syncing = True
        try:
            self.entry.set_text(str(self._value))
        finally:
            self._syncing = False
        self._update_button_sensitivity()
        if notify and self._on_change is not None:
            self._on_change(self._value, None)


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
        self._busy_importing = False
        self._busy_installing = False
        self._busy_rootfs_action = False
        self._rootfs_info = None
        self._busy_diagnostics = False
        self._update_status = "checking"
        self._latest_version = None
        self._update_check_in_progress = False
        self._update_install_in_progress = False
        self._update_init_source_id = None
        self._update_poll_source_id = None
        self._saved_strict_seccomp = None
        self._saved_landlock = None
        self._cpu_clamp_status = None
        self._ram_clamp_status = None
        self._busy_stopping = False
        self._stop_requested = False
        self._launch_id = 0
        self._proc_lock = threading.Lock()
        self._session_captures = {}
        self._active_finish_capture = None
        self.selected_profile = None
        self._sandbox_proc = None
        self._clipboard_bridge = None
        self._clipboard_missing_warned = False
        self.watchdog_enabled = self.user_settings["watchdog_enabled"]
        self.session_report_enabled = self.user_settings.get(
            "session_report_enabled", False
        )
        self._last_cpu_sample = None
        self._last_cpu_display = None
        self._import_file_dialog = None
        self._report_export_dialog = None
        self._session_report_tracker = None
        self._last_session_report = None
        self._transfer_queue = ImportTransferQueue(
            on_change=self._schedule_transfer_queue_refresh
        )
        self._updating_settings = False
        self._status_data = {}
        self._status_refresh_pending = False
        self._closing = False
        self._poll_source_id = None
        self._poll_interval_secs = None
        self._last_idle_fingerprint = None
        self._watchdog_strikes = 0
        self._watchdog_state = "idle"
        self._watchdog_unresponsive = False
        self._watchdog_reason_key = None
        self._cgroup_event_counters = {}
        self._status_diagnostic = None
        self._last_status_diagnostic = None
        self._last_status_diagnostic_language = None
        self._last_cgroup_error = None
        self._last_cgroup_error_language = None
        self._end_mark = None
        self.translatable = []
        self.window = Adw.ApplicationWindow(application=application)
        self.window.add_css_class("safebox-main")
        self.screen_workarea = self._host_screen_workarea()
        self.window.set_default_size(
            min(1040, max(760, self.screen_workarea[0] - 48)),
            min(720, max(540, self.screen_workarea[1] - 48)),
        )
        self.window.set_title(f"SafeBox {self.version}")
        self.window.connect("close-request", self._on_window_close_request)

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
        root_box = Gtk.Box(orientation=Gtk.Orientation.VERTICAL, spacing=0)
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
        self.btn_fullscreen = Gtk.Button.new_from_icon_name("view-fullscreen-symbolic")
        self.btn_fullscreen.set_tooltip_text(
            translate(self.language, "fullscreen_enter")
        )
        self.btn_fullscreen.connect("clicked", self._toggle_window_fullscreen)
        header.pack_end(self.btn_fullscreen)
        self.window.connect("notify::fullscreened", self._sync_window_fullscreen_ui)
        key_ctrl = Gtk.EventControllerKey()
        key_ctrl.connect("key-pressed", self._on_window_key_pressed)
        self.window.add_controller(key_ctrl)
        root_box.append(header)
        nav_content = self._create_navigation()
        nav_content.set_vexpand(True)
        root_box.append(nav_content)
        self.window.set_content(root_box)

        self.append_log(translate(self.language, "sandbox_ready_log", version=self.version))
        self.append_log(translate(self.language, "console_help_hint"))
        self.refresh_status()
        self._schedule_status_poll()
        self._schedule_update_checks()

    def _install_styles(self):
        provider = self.Gtk.CssProvider()
        provider.load_from_data(APP_CSS.encode("utf-8"))
        self.Gtk.StyleContext.add_provider_for_display(
            self.Gdk.Display.get_default(),
            provider,
            self.Gtk.STYLE_PROVIDER_PRIORITY_APPLICATION,
        )

    def _apply_bound_text(self, widget, method, text):
        if (
            method in ("set_title", "set_description")
            and hasattr(self, "Adw")
            and hasattr(self.Adw, "PreferencesGroup")
            and isinstance(widget, self.Adw.PreferencesGroup)
        ):
            if hasattr(self, "GLib") and hasattr(self.GLib, "markup_escape_text"):
                text = self.GLib.markup_escape_text(text)
            else:
                text = (
                    text.replace("&", "&amp;")
                    .replace("<", "&lt;")
                    .replace(">", "&gt;")
                )
        getattr(widget, method)(text)

    def _bind(self, widget, method, key):
        self.translatable.append((widget, method, key))
        self._apply_bound_text(widget, method, translate(self.language, key))
        return widget

    def _bind_ui(self, widget, method, key, **kwargs):
        if not hasattr(self, "_ui_translatable"):
            self._ui_translatable = []
        self._ui_translatable.append((widget, method, key, kwargs))
        self._apply_bound_text(widget, method, _ui_label(self.language, key, **kwargs))
        return widget

    def _page_box(self):
        box = self.Gtk.Box(orientation=self.Gtk.Orientation.VERTICAL, spacing=14)
        box.set_margin_top(24)
        box.set_margin_bottom(24)
        box.set_margin_start(32)
        box.set_margin_end(32)
        return box

    def _page_header(self, page, title_key, subtitle_key, is_ui_subtitle=True):
        header_box = self.Gtk.Box(orientation=self.Gtk.Orientation.VERTICAL, spacing=4)
        header_box.set_margin_bottom(4)
        title = self.Gtk.Label(xalign=0)
        title.add_css_class("sb-page-title")
        self._bind(title, "set_text", title_key)
        header_box.append(title)
        subtitle = self.Gtk.Label(xalign=0, wrap=True)
        subtitle.add_css_class("sb-page-subtitle")
        if is_ui_subtitle:
            self._bind_ui(subtitle, "set_text", subtitle_key)
        else:
            self._bind(subtitle, "set_text", subtitle_key)
        header_box.append(subtitle)
        page.append(header_box)
        return header_box

    def _add_scrolled_page(self, page, name):
        scrolled = self.Gtk.ScrolledWindow()
        scrolled.set_policy(
            self.Gtk.PolicyType.NEVER, self.Gtk.PolicyType.AUTOMATIC
        )
        scrolled.set_vexpand(True)
        scrolled.set_child(page)
        self.pages.add_titled(scrolled, name, translate(self.language, name))

    def _preferences_group(self, page, key, ui_title=False):
        group = self.Adw.PreferencesGroup()
        if ui_title:
            self._bind_ui(group, "set_title", key)
        else:
            self._bind(group, "set_title", key)
        group.set_margin_top(6)
        group.set_margin_bottom(6)
        page.append(group)
        return group

    def _action_row(self, group, title_key, subtitle_key):
        row = self.Adw.ActionRow()
        if hasattr(row, "set_use_markup"):
            row.set_use_markup(False)
        self._bind(row, "set_title", title_key)
        self._bind(row, "set_subtitle", subtitle_key)
        group.add(row)
        return row

    def _create_navigation(self):
        Gtk, Adw = self.Gtk, self.Adw
        self.pages = Gtk.Stack()
        self.pages.set_transition_type(Gtk.StackTransitionType.CROSSFADE)
        self.pages.set_transition_duration(140)

        self._build_overview()
        self._build_resources()
        self._build_permissions()
        self._build_console()
        self._build_settings()
        self._build_about()
        self._update_overview_summary()

        sidebar_box = Gtk.Box(orientation=Gtk.Orientation.VERTICAL, spacing=0)
        sidebar_box.add_css_class("sb-sidebar")
        self.nav_list = Gtk.ListBox()
        self.nav_list.set_selection_mode(Gtk.SelectionMode.SINGLE)
        self.nav_list.add_css_class("navigation-sidebar")
        self.nav_list.set_vexpand(True)
        self.nav_rows = []
        nav_items = (
            ("overview", "go-home-symbolic"),
            ("resources", "video-display-symbolic"),
            ("permissions", "security-high-symbolic"),
            ("console", "utilities-terminal-symbolic"),
            ("settings", "emblem-system-symbolic"),
            ("about", "help-about-symbolic"),
        )
        for index, (key, icon_name) in enumerate(nav_items):
            row = Gtk.ListBoxRow()
            row_box = Gtk.Box(orientation=Gtk.Orientation.HORIZONTAL, spacing=10)
            row_box.set_margin_top(10)
            row_box.set_margin_bottom(10)
            row_box.set_margin_start(12)
            row_box.set_margin_end(12)
            icon = Gtk.Image.new_from_icon_name(icon_name)
            icon.set_pixel_size(16)
            label = Gtk.Label(xalign=0)
            self._bind(label, "set_text", key)
            row_box.append(icon)
            row_box.append(label)
            row.set_child(row_box)
            row.set_name(str(index))
            self.nav_rows.append(row)
            self.nav_list.append(row)
        self.nav_list.connect("row-selected", self._on_navigation_selected)
        sidebar_box.append(self.nav_list)

        self.sidebar_footer_box = Gtk.Box(
            orientation=Gtk.Orientation.HORIZONTAL, spacing=0
        )
        self.sidebar_footer_box.add_css_class("sb-sidebar-footer")
        self.sidebar_footer = Gtk.Label(xalign=0)
        self.sidebar_footer_status = Gtk.Label(xalign=0)
        self.sidebar_footer_box.append(self.sidebar_footer)
        self.sidebar_footer_box.append(self.sidebar_footer_status)
        self._update_sidebar_footer()
        sidebar_box.append(self.sidebar_footer_box)

        sidebar_box.set_size_request(220, -1)
        self.sidebar_box = sidebar_box
        self.pages.set_hexpand(True)
        self.pages.set_vexpand(True)

        leaflet = Adw.Leaflet()
        leaflet.set_can_navigate_back(True)
        leaflet.append(sidebar_box)
        leaflet.append(self.pages)
        self.split_view = leaflet
        leaflet.connect("notify::folded", self._on_split_collapsed)
        self.nav_list.select_row(self.nav_rows[0])
        return leaflet

    def _build_overview(self):
        Gtk = self.Gtk
        page = self._page_box()

        # Top row: left title + subtitle + status dot/text, right optional RootFS install action
        top_row = Gtk.Box(orientation=Gtk.Orientation.HORIZONTAL, spacing=16)
        top_left = Gtk.Box(orientation=Gtk.Orientation.VERTICAL, spacing=4)
        top_left.set_hexpand(True)
        page_title = Gtk.Label(xalign=0)
        page_title.add_css_class("sb-page-title")
        self._bind(page_title, "set_text", "overview")
        top_left.append(page_title)

        sub_row = Gtk.Box(orientation=Gtk.Orientation.HORIZONTAL, spacing=8)
        sub_row.set_valign(Gtk.Align.CENTER)
        self.hero_description = Gtk.Label(xalign=0, wrap=True)
        self.hero_description.add_css_class("sb-page-subtitle")
        self._bind(self.hero_description, "set_text", "subtitle")
        sub_row.append(self.hero_description)

        self.status_dot = Gtk.Box()
        self.status_dot.add_css_class("sb-status-dot")
        self.status_dot.set_valign(Gtk.Align.CENTER)
        sub_row.append(self.status_dot)

        self.status_badge = Gtk.Label()
        self.status_badge.add_css_class("status-pill")
        self.status_badge.set_valign(Gtk.Align.CENTER)
        sub_row.append(self.status_badge)
        top_left.append(sub_row)
        top_row.append(top_left)

        top_actions = Gtk.Box(orientation=Gtk.Orientation.HORIZONTAL, spacing=8)
        top_actions.set_valign(Gtk.Align.CENTER)
        self.btn_install_rootfs = Gtk.Button()
        self._bind(self.btn_install_rootfs, "set_label", "install_rootfs")
        self.btn_install_rootfs.add_css_class("sb-outline")
        self.btn_install_rootfs.set_valign(Gtk.Align.CENTER)
        self.btn_install_rootfs.connect("clicked", self._start_rootfs_install)
        top_actions.append(self.btn_install_rootfs)
        top_row.append(top_actions)
        page.append(top_row)

        # Status card (single horizontal white card)
        status_card = Gtk.Box(orientation=Gtk.Orientation.HORIZONTAL, spacing=14)
        status_card.add_css_class("sb-card")
        shield_icon = Gtk.Image.new_from_icon_name("security-high-symbolic")
        shield_icon.set_pixel_size(24)
        shield_icon.set_valign(Gtk.Align.CENTER)
        status_card.append(shield_icon)

        status_text_box = Gtk.Box(orientation=Gtk.Orientation.VERTICAL, spacing=4)
        status_text_box.set_hexpand(True)
        self.overview_status_title = Gtk.Label(xalign=0)
        self.overview_status_title.add_css_class("sb-card-title")
        self._bind_ui(self.overview_status_title, "set_text", "overview_ready_title")
        status_text_box.append(self.overview_status_title)

        badges_row = Gtk.Box(orientation=Gtk.Orientation.HORIZONTAL, spacing=8)
        self.profile_badge = Gtk.Label()
        self.profile_badge.add_css_class("status-pill")
        self.rootfs_badge = Gtk.Label()
        self.rootfs_badge.add_css_class("warning-pill")
        badges_row.append(self.profile_badge)
        badges_row.append(self.rootfs_badge)
        status_text_box.append(badges_row)

        self.host_mode_notice = Gtk.Label(xalign=0, wrap=True)
        self.host_mode_notice.add_css_class("muted")
        self.host_mode_notice.set_visible(False)
        status_text_box.append(self.host_mode_notice)
        status_card.append(status_text_box)

        self.overview_status_actions = Gtk.Box(
            orientation=Gtk.Orientation.HORIZONTAL, spacing=8
        )
        self.overview_status_actions.set_valign(Gtk.Align.CENTER)

        self.btn_overview_diagnostics = Gtk.Button()
        self._bind_ui(
            self.btn_overview_diagnostics, "set_label", "overview_diagnostics_btn"
        )
        self.btn_overview_diagnostics.add_css_class("sb-outline")
        self.btn_overview_diagnostics.set_valign(Gtk.Align.CENTER)
        self.btn_overview_diagnostics.connect(
            "clicked", self._on_overview_diagnostics_clicked
        )
        self.overview_status_actions.append(self.btn_overview_diagnostics)

        self.btn_start = Gtk.Button()
        self._bind(self.btn_start, "set_label", "start")
        self.btn_start.add_css_class("suggested-action")
        self.btn_start.set_valign(Gtk.Align.CENTER)
        self.btn_start.connect("clicked", self._on_primary_action_clicked)
        self.overview_status_actions.append(self.btn_start)

        status_card.append(self.overview_status_actions)
        page.append(status_card)

        # 4 strictly read-only summary rows in one grouped white card
        self.overview_summary_list = Gtk.ListBox()
        self.overview_summary_list.set_selection_mode(Gtk.SelectionMode.NONE)
        self.overview_summary_list.add_css_class("sb-card-list")

        summary_defs = (
            ("overview_summary_profile", "overview_val_profile", "security-high-symbolic"),
            ("overview_summary_resources", "overview_val_resources", "preferences-system-time-symbolic"),
            ("overview_summary_display", "overview_val_display", "video-display-symbolic"),
            ("overview_summary_isolation", "overview_val_isolation", "dialog-information-symbolic"),
        )
        for title_key, val_attr, icon_name in summary_defs:
            row = Gtk.ListBoxRow()
            row.set_activatable(False)
            row.set_selectable(False)
            row_box = Gtk.Box(orientation=Gtk.Orientation.HORIZONTAL, spacing=12)
            row_icon = Gtk.Image.new_from_icon_name(icon_name)
            row_icon.set_pixel_size(16)
            row_box.append(row_icon)
            row_title = Gtk.Label(xalign=0)
            row_title.add_css_class("sb-card-title")
            row_title.set_hexpand(True)
            self._bind_ui(row_title, "set_text", title_key)
            row_box.append(row_title)

            val_label = Gtk.Label(xalign=1)
            val_label.add_css_class("sb-summary-value")
            setattr(self, val_attr, val_label)
            row_box.append(val_label)

            row.set_child(row_box)
            self.overview_summary_list.append(row)
        page.append(self.overview_summary_list)

        # Quiet bottom status line
        self.overview_footer = Gtk.Label(xalign=0, wrap=True)
        self.overview_footer.add_css_class("sb-footer-note")
        self.overview_footer.set_text(
            _ui_label(self.language, "overview_footer", version=self.version)
        )
        page.append(self.overview_footer)
        self._add_scrolled_page(page, "overview")

    def _on_overview_diagnostics_clicked(self, *_args):
        self.nav_list.select_row(self.nav_rows[3])
        self._refresh_diagnostics(None)

    def _update_overview_summary(self):
        if not hasattr(self, "overview_val_profile"):
            return
        if getattr(self, "selected_profile", None) is None:
            prof_text = translate(self.language, "active_profile_none")
        else:
            active_name = getattr(self, "active_profile_name", None) or self.selected_profile
            prof_text = translate(self.language, f"active_profile_{active_name}")
        self.overview_val_profile.set_text(prof_text)

        if hasattr(self, "cpu_combo") and hasattr(self, "ram_stepper"):
            cpu_val = int(self.cpu_combo.get_value())
            ram_mb = int(self.ram_stepper.get_value())
            self.overview_val_resources.set_text(f"{cpu_val} CPU · {ram_mb} MB RAM")

        if hasattr(self, "res_combo"):
            res = self._combo_value(self.res_combo) or ""
            is_fs = (
                hasattr(self, "chk_start_fullscreen")
                and self.chk_start_fullscreen.get_active()
            )
            mode_lbl = _ui_label(
                self.language,
                "overview_mode_fullscreen" if is_fs else "overview_mode_windowed",
            )
            self.overview_val_display.set_text(
                f"{res} · {mode_lbl}" if res else mode_lbl
            )

        layers = []
        if hasattr(self, "chk_seccomp") and self.chk_seccomp.get_active():
            layers.append("Seccomp")
        if hasattr(self, "chk_landlock") and self.chk_landlock.get_active():
            layers.append("Landlock")
        if hasattr(self, "chk_identity_mask") and self.chk_identity_mask.get_active():
            layers.append("UTC")
        if hasattr(self, "chk_quarantine_export") and self.chk_quarantine_export.get_active():
            layers.append("Karantina" if self.language == "tr" else "Quarantine")
        if hasattr(self, "chk_non_dumpable") and self.chk_non_dumpable.get_active():
            layers.append("Non-dumpable")
        self.overview_val_isolation.set_text(
            " · ".join(layers)
            if layers
            else _ui_label(self.language, "overview_isolation_standard")
        )

    def _combo_row(self, group, title_key, values, active):
        row = self.Adw.ComboRow()
        if hasattr(row, "set_use_markup"):
            row.set_use_markup(False)
        self._bind(row, "set_title", title_key)
        if hasattr(row, "set_subtitle_lines"):
            row.set_subtitle_lines(2)
        model = self.Gtk.StringList.new(values)
        row.set_model(model)
        row.set_selected(active)
        group.add(row)
        return row

    def _build_resources(self):
        Gtk, Adw = self.Gtk, self.Adw
        page = self._page_box()
        self._page_header(page, "resources", "resources_subtitle")

        resources = self._preferences_group(
            page, "resources_group_hardware", ui_title=True
        )
        self.max_cpu_count = max(1, allowed_cpu_count())
        self.cpu_row = Adw.ActionRow()
        if hasattr(self.cpu_row, "set_use_markup"):
            self.cpu_row.set_use_markup(False)
        self._bind(self.cpu_row, "set_title", "cpu")
        self.cpu_combo = _CenteredStepper(
            Gtk,
            min_val=1,
            max_val=self.max_cpu_count,
            step=1,
            value=self.user_settings["cpu_limit"],
            width_chars=3,
            on_change=self._on_cpu_stepper_changed,
        )
        self.cpu_row.add_suffix(self.cpu_combo.widget)
        resources.add(self.cpu_row)
        self._update_cpu_hint()

        low_compat = self.user_settings.get("ram_limit_mb", 512) < 512
        self.ram_min_mb, self.ram_max_mb = ram_mb_bounds(allow_low_min=low_compat)
        initial_ram_mb = max(
            self.ram_min_mb,
            min(
                self.ram_max_mb,
                int(
                    self.user_settings.get(
                        "ram_limit_mb", self.user_settings["ram_limit"] * 1024
                    )
                ),
            ),
        )
        self.ram_row = Adw.ActionRow()
        if hasattr(self.ram_row, "set_use_markup"):
            self.ram_row.set_use_markup(False)
        self._bind(self.ram_row, "set_title", "memory")
        self.ram_stepper = _CenteredStepper(
            Gtk,
            min_val=self.ram_min_mb,
            max_val=self.ram_max_mb,
            step=256,
            value=initial_ram_mb,
            width_chars=6,
            unit_label="MB",
            on_change=self._on_ram_stepper_changed,
        )
        self.ram_row.add_suffix(self.ram_stepper.widget)
        resources.add(self.ram_row)
        self._update_memory_hint()

        self.pids_combo = self._combo_row(
            resources,
            "pids_limit",
            [
                translate(self.language, f"pids_limit_{limit}")
                for limit in PIDS_LIMIT_OPTIONS
            ],
            PIDS_LIMIT_OPTIONS.index(DEFAULT_PERMISSIONS.pids_max),
        )
        self._bind(self.pids_combo, "set_subtitle", "pids_limit_description")
        self.pids_combo.connect("notify::selected", self._on_permission_toggled)

        self.chk_disable_swap = self._permission_row(
            resources,
            "chk_disable_swap",
            "disable_swap",
            "disable_swap_description",
            DEFAULT_PERMISSIONS.disable_swap,
            False,
        )
        self.chk_disable_swap.connect("notify::active", self._on_permission_toggled)

        display = self._preferences_group(
            page, "resources_group_display", ui_title=True
        )
        self.resolutions = available_resolutions(
            *self.screen_workarea,
            monitor_size=getattr(self, "screen_monitor_size", None),
        )
        if not self.resolutions:
            self.resolutions = ("800x600",)
        if self.user_settings["resolution"] not in self.resolutions:
            fitted = fit_resolution_to_workarea(
                self.user_settings["resolution"], *self.screen_workarea
            )
            self.user_settings["resolution"] = (
                fitted if fitted in self.resolutions else self.resolutions[-1]
            )
        self.res_combo = self._combo_row(
            display,
            "resolution",
            list(self.resolutions),
            self.resolutions.index(self.user_settings["resolution"]),
        )
        self.res_combo.connect("notify::selected", self._on_resource_setting_changed)

        self.chk_start_fullscreen = self._compat_switch_row(
            display,
            "chk_start_fullscreen",
            "start_fullscreen",
            "start_fullscreen_description",
            bool(self.user_settings.get("start_fullscreen", False)),
        )
        self.chk_start_fullscreen.connect(
            "notify::active", self._on_resource_setting_changed
        )
        self._update_resolution_hint()

        self.hardware_acceleration = self._compat_switch_row(
            display,
            "hardware_acceleration",
            "hardware_acceleration",
            "hardware_acceleration_description",
            DEFAULT_PERMISSIONS.hardware_acceleration,
        )
        self.hardware_acceleration.set_sensitive(False)

        monitor = self._preferences_group(page, "live_monitor")
        for title_key, attribute in (
            ("cpu_usage", "cpu_usage_value"),
            ("memory_usage", "memory_usage_value"),
            ("pids_usage", "pids_usage_value"),
        ):
            row = Adw.ActionRow()
            if hasattr(row, "set_use_markup"):
                row.set_use_markup(False)
            self._bind(row, "set_title", title_key)
            value = Gtk.Label(label=translate(self.language, "resource_sampling"))
            value.add_css_class("sb-summary-value")
            row.add_suffix(value)
            monitor.add(row)
            setattr(self, attribute, value)

        self._add_scrolled_page(page, "resources")

    def _permission_row(self, group, attribute, title_key, subtitle_key, enabled, warning):
        wrapper = self._compat_switch_row(
            group, attribute, title_key, subtitle_key, enabled
        )
        if warning:
            badge = self.Gtk.Label()
            badge.add_css_class("permission-warning-pill")
            badge.set_valign(self.Gtk.Align.CENTER)
            self._bind(badge, "set_text", "high_impact")
            wrapper.add_suffix(badge)
        return wrapper

    def _compat_switch_row(self, group, attribute, title_key, subtitle_key, enabled):
        """Libadwaita 1.2-compatible switch row using Adw.ActionRow + Gtk.Switch."""
        row = self.Adw.ActionRow()
        if hasattr(row, "set_use_markup"):
            row.set_use_markup(False)
        self._bind(row, "set_title", title_key)
        self._bind(row, "set_subtitle", subtitle_key)
        switch = self.Gtk.Switch()
        switch.set_active(enabled)
        switch.set_valign(self.Gtk.Align.CENTER)
        row.add_suffix(switch)
        row.set_activatable_widget(switch)
        group.add(row)
        wrapper = _CompatSwitchRow(row, switch)
        setattr(self, attribute, wrapper)
        return wrapper

    def _build_permissions(self):
        Gtk, Adw = self.Gtk, self.Adw
        page = self._page_box()
        self._page_header(page, "permissions", "permissions_subtitle")

        # Security profile segmented button card
        profile_group = self._preferences_group(
            page, "permissions_group_profile", ui_title=True
        )
        self.profile_segment_row = Adw.ActionRow()
        if hasattr(self.profile_segment_row, "set_use_markup"):
            self.profile_segment_row.set_use_markup(False)
        self._bind_ui(
            self.profile_segment_row, "set_title", "permissions_active_profile"
        )
        self._bind(
            self.profile_segment_row, "set_subtitle", "security_profile_description"
        )
        seg_box = Gtk.Box(orientation=Gtk.Orientation.HORIZONTAL, spacing=0)
        seg_box.add_css_class("linked")
        seg_box.add_css_class("sb-profile-segment")
        seg_box.set_valign(Gtk.Align.CENTER)
        self.profile_buttons = {}
        for profile in (*SECURITY_PROFILES, "custom"):
            btn = Gtk.ToggleButton()
            self._bind(btn, "set_label", f"active_profile_{profile}")
            btn.connect("toggled", self._on_profile_button_toggled, profile)
            seg_box.append(btn)
            self.profile_buttons[profile] = btn
        self.profile_segment_row.add_suffix(seg_box)
        profile_group.add(self.profile_segment_row)

        # Backing ComboRow synchronized with profile_buttons for API/smoke-test compatibility
        self.profile_combo = Adw.ComboRow()
        if hasattr(self.profile_combo, "set_use_markup"):
            self.profile_combo.set_use_markup(False)
        self._bind(self.profile_combo, "set_title", "security_profile")
        self._bind(self.profile_combo, "set_subtitle", "security_profile_description")
        self.profile_combo.set_model(
            Gtk.StringList.new(
                [
                    "—",
                    *[
                        translate(self.language, f"profile_{profile}")
                        for profile in SECURITY_PROFILES
                    ],
                ]
            )
        )
        self.profile_combo.set_selected(0)
        self.profile_combo.connect("notify::selected", self._on_profile_selected)

        group = self._preferences_group(
            page, "permissions_group_isolation", ui_title=True
        )
        self.chk_net = self._permission_row(
            group, "chk_net", "network", "network_description",
            DEFAULT_PERMISSIONS.network, True,
        )
        self.chk_strict_seccomp = self._permission_row(
            group,
            "chk_strict_seccomp",
            "strict_seccomp",
            "strict_seccomp_description",
            DEFAULT_PERMISSIONS.strict_seccomp,
            False,
        )
        self.chk_audio = self._permission_row(
            group, "chk_audio", "audio", "audio_description",
            DEFAULT_PERMISSIONS.audio, True,
        )
        self.chk_seccomp = self._permission_row(
            group, "chk_seccomp", "seccomp", "seccomp_description",
            DEFAULT_PERMISSIONS.seccomp, False,
        )
        self.seccomp_warning_badge = self.Gtk.Label()
        self.seccomp_warning_badge.add_css_class("permission-warning-pill")
        self.seccomp_warning_badge.set_valign(self.Gtk.Align.CENTER)
        self._bind(self.seccomp_warning_badge, "set_text", "reduced_protection")
        self.seccomp_warning_badge.set_visible(not DEFAULT_PERMISSIONS.seccomp)
        self.chk_seccomp.add_suffix(self.seccomp_warning_badge)
        self.chk_identity_mask = self._permission_row(
            group,
            "chk_identity_mask",
            "identity_mask",
            "identity_mask_description",
            DEFAULT_PERMISSIONS.identity_mask,
            False,
        )
        self.chk_landlock = self._compat_switch_row(
            group,
            "chk_landlock",
            "landlock_lsm",
            "landlock_lsm_description",
            DEFAULT_PERMISSIONS.landlock,
        )
        self.chk_non_dumpable = self._compat_switch_row(
            group,
            "chk_non_dumpable",
            "non_dumpable",
            "non_dumpable_description",
            DEFAULT_PERMISSIONS.non_dumpable,
        )
        self.chk_quarantine_export = self._permission_row(
            group,
            "chk_quarantine_export",
            "quarantine_export",
            "quarantine_export_description",
            DEFAULT_PERMISSIONS.quarantine_export,
            False,
        )
        self.chk_experimental_writable = self._permission_row(
            group,
            "chk_experimental_writable",
            "experimental_writable_rootfs",
            "experimental_writable_rootfs_description",
            DEFAULT_PERMISSIONS.experimental_writable_rootfs,
            False,
        )
        self.chk_share = self._permission_row(
            group, "chk_share", "shared_folder", "shared_folder_description",
            DEFAULT_PERMISSIONS.shared_folder, True,
        )
        self.chk_experimental_sudo = self._compat_switch_row(
            group,
            "chk_experimental_sudo",
            "experimental_sudo",
            "experimental_sudo_description",
            DEFAULT_PERMISSIONS.experimental_sudo,
        )
        self.experimental_badge = self.Gtk.Label()
        self.experimental_badge.add_css_class("permission-warning-pill")
        self.experimental_badge.set_valign(self.Gtk.Align.CENTER)
        self._bind(self.experimental_badge, "set_text", "experimental_badge")
        self.chk_experimental_sudo.add_suffix(self.experimental_badge)
        self.clipboard_combo = self._combo_row(
            group,
            "clipboard_sharing",
            [
                translate(self.language, f"clipboard_mode_{mode}")
                for mode in CLIPBOARD_MODES
            ],
            CLIPBOARD_MODES.index(DEFAULT_PERMISSIONS.clipboard_mode),
        )
        self.clipboard_warning_badge = self.Gtk.Label()
        self.clipboard_warning_badge.add_css_class("permission-warning-pill")
        self.clipboard_warning_badge.set_valign(self.Gtk.Align.CENTER)
        self._bind(self.clipboard_warning_badge, "set_text", "high_impact")
        self.clipboard_warning_badge.set_visible(False)
        self.clipboard_combo.add_suffix(self.clipboard_warning_badge)
        self.clipboard_combo.connect("notify::selected", self._on_clipboard_mode_changed)
        self.clipboard_size_combo = self._combo_row(
            group,
            "clipboard_size_limit",
            [
                translate(self.language, "clipboard_size_64k"),
                translate(self.language, "clipboard_size_256k"),
                translate(self.language, "clipboard_size_1m"),
            ],
            CLIPBOARD_SIZE_LIMITS.index(DEFAULT_PERMISSIONS.clipboard_max_bytes),
        )
        self._bind(
            self.clipboard_size_combo,
            "set_subtitle",
            "clipboard_size_limit_description",
        )
        self.clipboard_size_combo.connect(
            "notify::selected", self._on_clipboard_mode_changed
        )
        for row in (
            self.chk_seccomp,
            self.chk_strict_seccomp,
            self.chk_net,
            self.chk_audio,
            self.chk_share,
            self.chk_quarantine_export,
            self.chk_experimental_writable,
            self.chk_experimental_sudo,
            self.chk_identity_mask,
            self.chk_landlock,
            self.chk_non_dumpable,
        ):
            row.connect("notify::active", self._on_permission_toggled)

        transfer_group = self._preferences_group(page, "file_transfer_group")
        import_row = self.Adw.ActionRow()
        if hasattr(import_row, "set_use_markup"):
            import_row.set_use_markup(False)
        self._bind(import_row, "set_title", "import_file")
        self._bind(import_row, "set_subtitle", "import_file_description")
        import_btn_box = self.Gtk.Box(
            orientation=self.Gtk.Orientation.HORIZONTAL, spacing=6
        )
        import_btn_box.set_valign(self.Gtk.Align.CENTER)
        self.btn_import_file = self.Gtk.Button()
        self._bind(self.btn_import_file, "set_label", "import_add_files")
        self.btn_import_file.add_css_class("sb-outline")
        self.btn_import_file.connect("clicked", self._choose_import_file)
        import_btn_box.append(self.btn_import_file)

        self.btn_import_cancel = self.Gtk.Button()
        self._bind(self.btn_import_cancel, "set_label", "import_cancel_transfer")
        self.btn_import_cancel.add_css_class("sb-outline")
        self.btn_import_cancel.set_visible(False)
        self.btn_import_cancel.connect("clicked", self._on_cancel_transfers_clicked)
        import_btn_box.append(self.btn_import_cancel)

        self.btn_import_clear = self.Gtk.Button()
        self._bind(self.btn_import_clear, "set_label", "import_clear_queue")
        self.btn_import_clear.add_css_class("sb-outline")
        self.btn_import_clear.set_visible(False)
        self.btn_import_clear.connect("clicked", self._on_clear_transfer_queue_clicked)
        import_btn_box.append(self.btn_import_clear)

        self.btn_import_start = self.Gtk.Button()
        self.btn_import_start.add_css_class("suggested-action")
        self.btn_import_start.set_visible(False)
        self.btn_import_start.connect("clicked", self._on_start_with_queued_files)
        import_btn_box.append(self.btn_import_start)

        import_row.add_suffix(import_btn_box)
        transfer_group.add(import_row)

        drop_card = self.Gtk.Box(
            orientation=self.Gtk.Orientation.VERTICAL, spacing=8
        )
        drop_card.add_css_class("sb-drop-zone")
        drop_label = self.Gtk.Label(xalign=0.5, wrap=True)
        self._bind(drop_label, "set_text", "import_drop_hint")
        drop_card.append(drop_label)
        self.import_drop_zone = drop_card
        self._install_import_drop_target(drop_card)
        transfer_group.add(drop_card)

        self.import_queue_summary_label = self.Gtk.Label(xalign=0)
        self.import_queue_summary_label.add_css_class("sb-card-subtitle")
        self.import_queue_summary_label.set_margin_top(6)
        transfer_group.add(self.import_queue_summary_label)

        self.import_queue_list = self.Gtk.ListBox()
        self.import_queue_list.set_selection_mode(self.Gtk.SelectionMode.NONE)
        self.import_queue_list.add_css_class("sb-card-list")
        self.import_queue_list.set_visible(False)
        transfer_group.add(self.import_queue_list)
        self._refresh_transfer_queue_ui()
        self._add_scrolled_page(page, "permissions")

    def _on_profile_button_toggled(self, button, profile):
        if self._updating_settings:
            return
        if not button.get_active():
            if getattr(self, "active_profile_name", None) == profile:
                self._updating_settings = True
                try:
                    button.set_active(True)
                finally:
                    self._updating_settings = False
            return
        if profile == "custom":
            self.selected_profile = "custom"
            self.active_profile_name = "custom"
            if hasattr(self, "profile_badge"):
                profile_name = translate(self.language, "active_profile_custom")
                self.profile_badge.set_text(
                    translate(
                        self.language, "active_profile_badge", profile=profile_name
                    )
                )
            if hasattr(self, "profile_combo"):
                prev_updating = self._updating_settings
                self._updating_settings = True
                try:
                    if self.profile_combo.get_selected() != 0:
                        self.profile_combo.set_selected(0)
                finally:
                    self._updating_settings = prev_updating
                self.profile_combo.set_subtitle(
                    translate(self.language, "security_profile_custom_hint")
                )
            if hasattr(self, "profile_segment_row"):
                self.profile_segment_row.set_subtitle(
                    translate(self.language, "security_profile_custom_hint")
                )
            self._sync_profile_buttons()
            self._update_overview_summary()
            return
        target_idx = SECURITY_PROFILES.index(profile) + 1
        if self.profile_combo.get_selected() != target_idx:
            self.profile_combo.set_selected(target_idx)
        else:
            self._apply_security_profile(profile)

    def _sync_profile_buttons(self):
        if not hasattr(self, "profile_buttons"):
            return
        active_prof = getattr(self, "active_profile_name", None)
        prev = self._updating_settings
        self._updating_settings = True
        try:
            for prof, btn in self.profile_buttons.items():
                want = active_prof == prof
                if btn.get_active() != want:
                    btn.set_active(want)
        finally:
            self._updating_settings = prev

    def _build_console(self):
        Gtk = self.Gtk
        page = self._page_box()
        self._page_header(page, "console", "console_subtitle")

        card = Gtk.Box(orientation=Gtk.Orientation.VERTICAL, spacing=12)
        card.add_css_class("sb-card")
        card.set_vexpand(True)

        frame = Gtk.Box(orientation=Gtk.Orientation.VERTICAL, spacing=0)
        frame.add_css_class("console-frame")
        frame.set_vexpand(True)
        self.console_view = Gtk.TextView()
        self.console_view.set_editable(False)
        self.console_view.set_monospace(True)
        self.console_view.set_wrap_mode(Gtk.WrapMode.WORD_CHAR)
        self.console_view.add_css_class("console")
        buf = self.console_view.get_buffer()
        self.error_tag = buf.create_tag("error")
        self.info_tag = buf.create_tag("info")
        self.warn_tag = buf.create_tag("warning")
        self.ok_tag = buf.create_tag("ok")
        self._update_error_tag_color()
        for side in ("top", "bottom", "start", "end"):
            getattr(self.console_view, f"set_margin_{side}")(12)
        scroll = Gtk.ScrolledWindow()
        scroll.set_min_content_height(260)
        scroll.set_vexpand(True)
        scroll.set_child(self.console_view)
        frame.append(scroll)
        card.append(frame)

        actions = Gtk.Box(orientation=Gtk.Orientation.HORIZONTAL, spacing=8)
        actions.set_halign(Gtk.Align.START)
        self.copy_button = Gtk.Button()
        self._bind(self.copy_button, "set_label", "copy")
        self.copy_button.add_css_class("sb-outline")
        self.copy_button.connect("clicked", self._copy_log)
        self.clear_button = Gtk.Button()
        self._bind(self.clear_button, "set_label", "clear")
        self.clear_button.add_css_class("sb-outline")
        self.clear_button.connect("clicked", self._clear_log)
        self.refresh_button = Gtk.Button()
        self._bind(self.refresh_button, "set_label", "refresh")
        self.refresh_button.add_css_class("sb-outline")
        self.refresh_button.connect("clicked", self._refresh_diagnostics)
        for button in (self.copy_button, self.clear_button, self.refresh_button):
            actions.append(button)
        card.append(actions)
        page.append(card)

        command_card = Gtk.Box(orientation=Gtk.Orientation.HORIZONTAL, spacing=10)
        command_card.add_css_class("sb-card")
        command_label = Gtk.Label()
        command_label.add_css_class("sb-card-title")
        self._bind(command_label, "set_text", "command")
        command_card.append(command_label)
        self.cmd_entry = Gtk.Entry()
        self._bind(self.cmd_entry, "set_placeholder_text", "command_placeholder")
        self.cmd_entry.set_hexpand(True)
        self.cmd_entry.connect("activate", self.on_run_command)
        command_card.append(self.cmd_entry)
        self.btn_run = Gtk.Button()
        self._bind(self.btn_run, "set_label", "run")
        self.btn_run.add_css_class("suggested-action")
        self.btn_run.connect("clicked", self.on_run_command)
        command_card.append(self.btn_run)
        page.append(command_card)

        report_card = Gtk.Box(orientation=Gtk.Orientation.HORIZONTAL, spacing=12)
        report_card.add_css_class("sb-card")
        report_text = Gtk.Box(orientation=Gtk.Orientation.VERTICAL, spacing=4)
        report_text.set_hexpand(True)
        report_title = Gtk.Label(xalign=0)
        report_title.add_css_class("sb-card-title")
        self._bind(report_title, "set_text", "session_report_card_title")
        report_text.append(report_title)
        self.session_report_summary_label = Gtk.Label(xalign=0, wrap=True)
        self.session_report_summary_label.add_css_class("sb-card-subtitle")
        report_text.append(self.session_report_summary_label)
        report_card.append(report_text)

        report_actions = Gtk.Box(orientation=Gtk.Orientation.HORIZONTAL, spacing=8)
        report_actions.set_valign(Gtk.Align.CENTER)
        self.btn_export_report_json = Gtk.Button()
        self._bind(self.btn_export_report_json, "set_label", "session_report_export_json")
        self.btn_export_report_json.add_css_class("sb-outline")
        self.btn_export_report_json.connect(
            "clicked", lambda *_a: self._choose_report_export_path("json")
        )
        report_actions.append(self.btn_export_report_json)
        self.btn_export_report_pdf = Gtk.Button()
        self._bind(self.btn_export_report_pdf, "set_label", "session_report_export_pdf")
        self.btn_export_report_pdf.add_css_class("sb-outline")
        self.btn_export_report_pdf.connect(
            "clicked", lambda *_a: self._choose_report_export_path("pdf")
        )
        report_actions.append(self.btn_export_report_pdf)
        report_card.append(report_actions)
        self.session_report_card = report_card
        page.append(report_card)
        self._refresh_session_report_ui()

        self.pages.add_titled(page, "console", translate(self.language, "console"))

    def _build_settings(self):
        page = self._page_box()
        self._page_header(page, "settings", "settings_subtitle")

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

        self.watchdog_switch = self._compat_switch_row(
            preferences,
            "watchdog_switch",
            "watchdog",
            "watchdog_description",
            self.watchdog_enabled,
        )
        self.watchdog_switch.connect("notify::active", self._on_watchdog_changed)

        self.session_report_switch = self._compat_switch_row(
            preferences,
            "session_report_switch",
            "session_report_setting",
            "session_report_setting_description",
            self.session_report_enabled,
        )
        self.session_report_switch.connect(
            "notify::active", self._on_session_report_toggled
        )

        # RootFS Management Center
        Gtk = self.Gtk
        self.rootfs_mgmt_group = self._preferences_group(page, "rootfs_mgmt_group")

        self.rootfs_version_row = self.Adw.ActionRow()
        if hasattr(self.rootfs_version_row, "set_use_markup"):
            self.rootfs_version_row.set_use_markup(False)
        self._bind(self.rootfs_version_row, "set_title", "rootfs_mgmt_version_row")
        self.rootfs_version_row.set_subtitle("—")
        self.rootfs_mgmt_group.add(self.rootfs_version_row)

        self.rootfs_disk_row = self.Adw.ActionRow()
        if hasattr(self.rootfs_disk_row, "set_use_markup"):
            self.rootfs_disk_row.set_use_markup(False)
        self._bind(self.rootfs_disk_row, "set_title", "rootfs_mgmt_disk_row")
        self.rootfs_disk_row.set_subtitle("—")
        self.rootfs_mgmt_group.add(self.rootfs_disk_row)

        self.rootfs_integrity_row = self.Adw.ActionRow()
        if hasattr(self.rootfs_integrity_row, "set_use_markup"):
            self.rootfs_integrity_row.set_use_markup(False)
        self._bind(self.rootfs_integrity_row, "set_title", "rootfs_mgmt_integrity_row")
        self.rootfs_integrity_badge = Gtk.Label()
        self.rootfs_integrity_badge.add_css_class("status-pill")
        self.rootfs_integrity_badge.set_valign(Gtk.Align.CENTER)
        self.rootfs_integrity_row.add_suffix(self.rootfs_integrity_badge)
        self.rootfs_mgmt_group.add(self.rootfs_integrity_row)

        self.rootfs_components_row = self.Adw.ActionRow()
        if hasattr(self.rootfs_components_row, "set_use_markup"):
            self.rootfs_components_row.set_use_markup(False)
        self._bind(
            self.rootfs_components_row, "set_title", "rootfs_mgmt_components_row"
        )
        self.rootfs_components_row.set_subtitle("—")
        self.rootfs_mgmt_group.add(self.rootfs_components_row)

        rootfs_actions_box = Gtk.Box(orientation=Gtk.Orientation.HORIZONTAL, spacing=8)
        rootfs_actions_box.set_margin_top(6)
        self.btn_rootfs_verify = Gtk.Button()
        self._bind(self.btn_rootfs_verify, "set_label", "rootfs_mgmt_verify_btn")
        self.btn_rootfs_verify.add_css_class("sb-outline")
        self.btn_rootfs_verify.connect(
            "clicked", lambda *_a: self._run_rootfs_mgmt_action("verify")
        )
        rootfs_actions_box.append(self.btn_rootfs_verify)

        self.btn_rootfs_clean_cache = Gtk.Button()
        self._bind(
            self.btn_rootfs_clean_cache, "set_label", "rootfs_mgmt_clean_cache_btn"
        )
        self.btn_rootfs_clean_cache.add_css_class("sb-outline")
        self.btn_rootfs_clean_cache.connect(
            "clicked", lambda *_a: self._confirm_rootfs_mgmt_action("clean-cache")
        )
        rootfs_actions_box.append(self.btn_rootfs_clean_cache)

        self.btn_rootfs_rollback = Gtk.Button()
        self._bind(self.btn_rootfs_rollback, "set_label", "rootfs_mgmt_rollback_btn")
        self.btn_rootfs_rollback.add_css_class("sb-outline")
        self.btn_rootfs_rollback.connect(
            "clicked", lambda *_a: self._confirm_rootfs_mgmt_action("rollback")
        )
        rootfs_actions_box.append(self.btn_rootfs_rollback)
        self.rootfs_mgmt_group.add(rootfs_actions_box)

        self.rootfs_active_lock_notice = Gtk.Label(xalign=0, wrap=True)
        self.rootfs_active_lock_notice.add_css_class("warning-pill")
        self.rootfs_active_lock_notice.set_margin_top(6)
        self._bind(
            self.rootfs_active_lock_notice, "set_text", "rootfs_mgmt_active_lock_notice"
        )
        self.rootfs_active_lock_notice.set_visible(False)
        self.rootfs_mgmt_group.add(self.rootfs_active_lock_notice)

        self.rootfs_progress_bar = Gtk.ProgressBar()
        self.rootfs_progress_bar.set_margin_top(6)
        self.rootfs_progress_bar.set_visible(False)
        self.rootfs_mgmt_group.add(self.rootfs_progress_bar)

        self.rootfs_action_status_label = Gtk.Label(xalign=0, wrap=True)
        self.rootfs_action_status_label.add_css_class("sb-card-subtitle")
        self.rootfs_action_status_label.set_margin_top(4)
        self.rootfs_action_status_label.set_visible(False)
        self.rootfs_mgmt_group.add(self.rootfs_action_status_label)

        self._sync_rootfs_mgmt_ui()
        self._update_permission_availability()
        self._refresh_settings_choices()
        self._add_scrolled_page(page, "settings")

    def _build_about(self):
        Gtk = self.Gtk
        page = self._page_box()
        self._page_header(page, "about", "about_subtitle")

        # Top white identity card
        id_card = Gtk.Box(orientation=Gtk.Orientation.HORIZONTAL, spacing=14)
        id_card.add_css_class("sb-card")
        shield = Gtk.Image.new_from_icon_name("security-high-symbolic")
        shield.set_pixel_size(36)
        shield.set_valign(Gtk.Align.CENTER)
        id_card.append(shield)

        id_text = Gtk.Box(orientation=Gtk.Orientation.VERTICAL, spacing=4)
        id_text.set_hexpand(True)
        id_title = Gtk.Label(label="SafeBox", xalign=0)
        id_title.add_css_class("sb-page-title")
        id_text.append(id_title)
        id_desc = Gtk.Label(xalign=0, wrap=True)
        id_desc.add_css_class("sb-card-subtitle")
        self._bind_ui(id_desc, "set_text", "about_hero_desc")
        id_text.append(id_desc)
        id_card.append(id_text)

        ver_pill = Gtk.Label()
        ver_pill.add_css_class("sb-version-pill")
        ver_pill.set_valign(Gtk.Align.CENTER)
        self._bind_ui(ver_pill, "set_text", "about_version_pill", version=self.version)
        id_card.append(ver_pill)
        page.append(id_card)

        # System & Infrastructure grouped white card (4 read-only rows)
        sys_heading = Gtk.Label(xalign=0)
        sys_heading.add_css_class("sb-section-title")
        self._bind_ui(sys_heading, "set_text", "about_group_system")
        page.append(sys_heading)

        sys_list = Gtk.ListBox()
        sys_list.set_selection_mode(Gtk.SelectionMode.NONE)
        sys_list.add_css_class("sb-card-list")
        host_os_name = _detect_host_os_name()
        for row_title_key, row_val_key in (
            ("about_row_core", "about_val_core"),
            ("about_row_engine", "about_val_engine"),
            ("about_row_layers", "about_val_layers"),
            ("about_row_target", None),
        ):
            row = Gtk.ListBoxRow()
            row.set_activatable(False)
            row.set_selectable(False)
            row_box = Gtk.Box(orientation=Gtk.Orientation.HORIZONTAL, spacing=12)
            lbl_left = Gtk.Label(xalign=0)
            lbl_left.add_css_class("sb-card-title")
            lbl_left.set_hexpand(True)
            self._bind_ui(lbl_left, "set_text", row_title_key)
            lbl_right = Gtk.Label(xalign=1)
            lbl_right.add_css_class("sb-summary-value")
            if row_val_key is None:
                lbl_right.set_text(host_os_name)
                self.about_host_os_label = lbl_right
            else:
                self._bind_ui(lbl_right, "set_text", row_val_key)
            row_box.append(lbl_left)
            row_box.append(lbl_right)
            row.set_child(row_box)
            sys_list.append(row)
        page.append(sys_list)

        # Version & Updates section (between System & Infrastructure and Links)
        self.about_updates_group = self._preferences_group(
            page, "about_version_updates_group"
        )
        self.about_version_row = self.Adw.ActionRow()
        if hasattr(self.about_version_row, "set_use_markup"):
            self.about_version_row.set_use_markup(False)
        self._bind(self.about_version_row, "set_title", "version")

        about_btn_box = Gtk.Box(orientation=Gtk.Orientation.HORIZONTAL, spacing=8)
        about_btn_box.set_valign(Gtk.Align.CENTER)

        self.btn_update_status_badge = Gtk.Label(xalign=1)
        self.btn_update_status_badge.set_valign(Gtk.Align.CENTER)
        about_btn_box.append(self.btn_update_status_badge)

        self.btn_check_updates = Gtk.Button()
        self._bind(self.btn_check_updates, "set_label", "update_check_btn")
        self.btn_check_updates.add_css_class("sb-outline")
        self.btn_check_updates.set_valign(Gtk.Align.CENTER)
        self.btn_check_updates.connect("clicked", self._on_manual_update_check_clicked)
        about_btn_box.append(self.btn_check_updates)

        self.btn_apply_update = Gtk.Button()
        self._bind(self.btn_apply_update, "set_label", "update_apply_btn")
        self.btn_apply_update.add_css_class("suggested-action")
        self.btn_apply_update.set_valign(Gtk.Align.CENTER)
        self.btn_apply_update.set_visible(False)
        self.btn_apply_update.connect("clicked", self._on_apply_update_clicked)
        about_btn_box.append(self.btn_apply_update)

        self.about_version_row.add_suffix(about_btn_box)
        self.about_updates_group.add(self.about_version_row)

        self.about_integrity_row = self.Adw.ActionRow()
        if hasattr(self.about_integrity_row, "set_use_markup"):
            self.about_integrity_row.set_use_markup(False)
        self._bind(self.about_integrity_row, "set_title", "update_integrity_row_title")
        self.about_updates_group.add(self.about_integrity_row)
        self._sync_update_status_widgets()

        # Links card
        links_heading = Gtk.Label(xalign=0)
        links_heading.add_css_class("sb-section-title")
        self._bind_ui(links_heading, "set_text", "about_group_links")
        page.append(links_heading)

        links_card = Gtk.Box(orientation=Gtk.Orientation.HORIZONTAL, spacing=12)
        links_card.add_css_class("sb-card")
        links_left = Gtk.Box(orientation=Gtk.Orientation.VERTICAL, spacing=2)
        links_left.set_hexpand(True)
        links_title = Gtk.Label(xalign=0)
        links_title.add_css_class("sb-card-title")
        self._bind_ui(links_title, "set_text", "about_links_title")
        links_sub = Gtk.Label(label="https://github.com/winexee/safebox", xalign=0)
        links_sub.add_css_class("sb-card-subtitle")
        links_left.append(links_title)
        links_left.append(links_sub)
        links_card.append(links_left)

        btn_box = Gtk.Box(orientation=Gtk.Orientation.HORIZONTAL, spacing=8)
        btn_box.set_valign(Gtk.Align.CENTER)
        releases_btn = Gtk.LinkButton.new_with_label(
            "https://github.com/winexee/safebox/releases",
            _ui_label(self.language, "about_release_notes"),
        )
        self._bind_ui(releases_btn, "set_label", "about_release_notes")
        releases_btn.add_css_class("sb-outline")
        github_btn = Gtk.LinkButton.new_with_label(
            "https://github.com/winexee/safebox",
            _ui_label(self.language, "about_github"),
        )
        self._bind_ui(github_btn, "set_label", "about_github")
        github_btn.add_css_class("sb-outline")
        btn_box.append(releases_btn)
        btn_box.append(github_btn)
        links_card.append(btn_box)
        page.append(links_card)

        self._add_scrolled_page(page, "about")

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
            self._update_resolution_hint()
            self.desktop_environment_combo.set_model(desktop_model)
            self.desktop_environment_combo.set_selected(
                DESKTOP_ENVIRONMENTS.index(self.user_settings["desktop_environment"])
            )
            profile_model = self.Gtk.StringList.new(
                [
                    "—",
                    *[
                        translate(self.language, f"profile_{profile}")
                        for profile in SECURITY_PROFILES
                    ],
                ]
            )
            self.profile_combo.set_model(profile_model)
            if getattr(self, "selected_profile", None) is None:
                self.profile_combo.set_selected(0)
            else:
                self.profile_combo.set_selected(
                    profile_index_for_state(
                        sandbox_mode=SANDBOX_MODES[self.sandbox_mode_combo.get_selected()],
                        seccomp=self.chk_seccomp.get_active(),
                        network=self.chk_net.get_active(),
                        audio=self.chk_audio.get_active(),
                        shared_folder=self.chk_share.get_active(),
                        overlayfs=(
                            hasattr(self, "chk_experimental_writable")
                            and self.chk_experimental_writable.get_active()
                        ),
                        experimental_sudo=(
                            hasattr(self, "chk_experimental_sudo")
                            and self.chk_experimental_sudo.get_active()
                        ),
                        clipboard_mode=self._current_clipboard_mode(),
                    )
                    + 1
                )
            if hasattr(self, "clipboard_combo"):
                selected_clip = self.clipboard_combo.get_selected()
                if selected_clip < 0 or selected_clip >= len(CLIPBOARD_MODES):
                    selected_clip = 0
                clipboard_model = self.Gtk.StringList.new(
                    [
                        translate(self.language, f"clipboard_mode_{mode}")
                        for mode in CLIPBOARD_MODES
                    ]
                )
                self.clipboard_combo.set_model(clipboard_model)
                self.clipboard_combo.set_selected(selected_clip)
            if hasattr(self, "clipboard_size_combo"):
                selected_size = self.clipboard_size_combo.get_selected()
                if selected_size < 0 or selected_size >= len(CLIPBOARD_SIZE_LIMITS):
                    selected_size = CLIPBOARD_SIZE_LIMITS.index(
                        DEFAULT_PERMISSIONS.clipboard_max_bytes
                    )
                size_model = self.Gtk.StringList.new(
                    [
                        translate(self.language, "clipboard_size_64k"),
                        translate(self.language, "clipboard_size_256k"),
                        translate(self.language, "clipboard_size_1m"),
                    ]
                )
                self.clipboard_size_combo.set_model(size_model)
                self.clipboard_size_combo.set_selected(selected_size)
            if hasattr(self, "pids_combo"):
                selected_pids = self.pids_combo.get_selected()
                if selected_pids < 0 or selected_pids >= len(PIDS_LIMIT_OPTIONS):
                    selected_pids = PIDS_LIMIT_OPTIONS.index(
                        DEFAULT_PERMISSIONS.pids_max
                    )
                pids_model = self.Gtk.StringList.new(
                    [
                        translate(self.language, f"pids_limit_{limit}")
                        for limit in PIDS_LIMIT_OPTIONS
                    ]
                )
                self.pids_combo.set_model(pids_model)
                self.pids_combo.set_selected(selected_pids)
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
        if getattr(self, "selected_profile", None) is None:
            self.selected_profile = "custom"
        self._save_user_settings()
        self._update_permission_availability()
        self.refresh_status()

    def _on_profile_selected(self, row, _property):
        if self._updating_settings:
            return
        selected = row.get_selected()
        if selected == 0:
            self.selected_profile = None
            self._update_active_profile_display()
            return
        if selected < 1 or selected > len(SECURITY_PROFILES):
            return
        profile = SECURITY_PROFILES[selected - 1]
        self._apply_security_profile(profile)

    def _apply_security_profile(self, profile):
        self.selected_profile = profile
        profile_values = security_profile_settings(profile)
        self._updating_settings = True
        try:
            self._saved_strict_seccomp = None
            self._saved_landlock = None
            self.sandbox_mode_combo.set_selected(
                SANDBOX_MODES.index(profile_values["sandbox_mode"])
            )
            self.chk_seccomp.set_active(profile_values["seccomp"])
            self.chk_net.set_active(profile_values["network"])
            self.chk_audio.set_active(profile_values["audio"])
            self.chk_share.set_active(profile_values["shared_folder"])
            if hasattr(self, "chk_experimental_writable"):
                self.chk_experimental_writable.set_active(
                    profile_values["overlayfs"]
                )
            if hasattr(self, "chk_experimental_sudo"):
                self.chk_experimental_sudo.set_active(
                    profile_values["experimental_sudo"]
                )
            if hasattr(self, "clipboard_combo"):
                self.clipboard_combo.set_selected(
                    CLIPBOARD_MODES.index(profile_values["clipboard_mode"])
                )
            if hasattr(self, "clipboard_size_combo"):
                self.clipboard_size_combo.set_selected(
                    CLIPBOARD_SIZE_LIMITS.index(DEFAULT_PERMISSIONS.clipboard_max_bytes)
                )
            if hasattr(self, "pids_combo"):
                self.pids_combo.set_selected(
                    PIDS_LIMIT_OPTIONS.index(DEFAULT_PERMISSIONS.pids_max)
                )
            if hasattr(self, "chk_disable_swap"):
                self.chk_disable_swap.set_active(DEFAULT_PERMISSIONS.disable_swap)
            if hasattr(self, "chk_strict_seccomp"):
                self.chk_strict_seccomp.set_active(DEFAULT_PERMISSIONS.strict_seccomp)
            if hasattr(self, "chk_identity_mask"):
                self.chk_identity_mask.set_active(DEFAULT_PERMISSIONS.identity_mask)
            if hasattr(self, "chk_quarantine_export"):
                self.chk_quarantine_export.set_active(
                    DEFAULT_PERMISSIONS.quarantine_export
                )
            if hasattr(self, "chk_landlock"):
                self.chk_landlock.set_active(DEFAULT_PERMISSIONS.landlock)
            if hasattr(self, "chk_non_dumpable"):
                self.chk_non_dumpable.set_active(DEFAULT_PERMISSIONS.non_dumpable)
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

    def _on_watchdog_changed(self, row, _property):
        if self._updating_settings:
            return
        self.watchdog_enabled = row.get_active()
        self._save_user_settings()
        self._advance_watchdog_state(self._status_data)
        self._sync_clipboard_bridge(self._status_data)
        self._update_status_labels()

    def _on_session_report_toggled(self, row, _property):
        if self._updating_settings:
            return
        self.session_report_enabled = bool(row.get_active())
        if not self.session_report_enabled:
            self._session_report_tracker = None
        self._save_user_settings()
        self._refresh_session_report_ui()

    def _on_permission_toggled(self, *_args):
        if self._updating_settings:
            return
        if getattr(self, "selected_profile", None) is None:
            self.selected_profile = "custom"
        self._update_permission_availability()

    def _current_clipboard_mode(self):
        combo = getattr(self, "clipboard_combo", None)
        if combo is None:
            return "off"
        idx = combo.get_selected()
        if 0 <= idx < len(CLIPBOARD_MODES):
            return CLIPBOARD_MODES[idx]
        return "off"

    def _current_clipboard_max_bytes(self):
        combo = getattr(self, "clipboard_size_combo", None)
        if combo is None:
            return DEFAULT_PERMISSIONS.clipboard_max_bytes
        idx = combo.get_selected()
        if 0 <= idx < len(CLIPBOARD_SIZE_LIMITS):
            return CLIPBOARD_SIZE_LIMITS[idx]
        return DEFAULT_PERMISSIONS.clipboard_max_bytes

    def _current_pids_max(self):
        combo = getattr(self, "pids_combo", None)
        if combo is None:
            return DEFAULT_PIDS_MAX
        idx = combo.get_selected()
        if 0 <= idx < len(PIDS_LIMIT_OPTIONS):
            return PIDS_LIMIT_OPTIONS[idx]
        return DEFAULT_PIDS_MAX

    def _current_disable_swap(self):
        sw = getattr(self, "chk_disable_swap", None)
        return bool(sw.get_active()) if sw is not None else DEFAULT_PERMISSIONS.disable_swap

    def _current_strict_seccomp(self):
        sw = getattr(self, "chk_strict_seccomp", None)
        return bool(sw.get_active()) if sw is not None else DEFAULT_PERMISSIONS.strict_seccomp

    def _current_identity_mask(self):
        sw = getattr(self, "chk_identity_mask", None)
        return bool(sw.get_active()) if sw is not None else DEFAULT_PERMISSIONS.identity_mask

    def _current_quarantine_export(self):
        sw = getattr(self, "chk_quarantine_export", None)
        return bool(sw.get_active()) if sw is not None else DEFAULT_PERMISSIONS.quarantine_export

    def _current_landlock(self):
        sw = getattr(self, "chk_landlock", None)
        return bool(sw.get_active()) if sw is not None else DEFAULT_PERMISSIONS.landlock

    def _current_non_dumpable(self):
        sw = getattr(self, "chk_non_dumpable", None)
        return bool(sw.get_active()) if sw is not None else DEFAULT_PERMISSIONS.non_dumpable

    def _on_clipboard_mode_changed(self, *_args):
        if self._updating_settings:
            return
        if getattr(self, "selected_profile", None) is None:
            self.selected_profile = "custom"
        self._clipboard_missing_warned = False
        self._update_permission_availability()
        if bool(getattr(self, "_status_data", {}).get("running")):
            self._sync_clipboard_bridge(self._status_data)

    def _update_active_profile_display(self):
        if not hasattr(self, "profile_badge"):
            return
        mode = SANDBOX_MODES[self.sandbox_mode_combo.get_selected()]
        if getattr(self, "selected_profile", None) is None and mode == "host":
            self.selected_profile = "custom"
        if getattr(self, "selected_profile", None) is None:
            self.active_profile_name = None
            profile_name = translate(self.language, "active_profile_none")
            self.profile_badge.set_text(
                translate(self.language, "active_profile_badge", profile=profile_name)
            )
            self.profile_badge.remove_css_class("status-pill")
            self.profile_badge.add_css_class("warning-pill")
            if hasattr(self, "profile_combo"):
                prev_updating = self._updating_settings
                self._updating_settings = True
                try:
                    if self.profile_combo.get_selected() != 0:
                        self.profile_combo.set_selected(0)
                finally:
                    self._updating_settings = prev_updating
                self.profile_combo.set_subtitle(
                    translate(self.language, "security_profile_description")
                )
            if hasattr(self, "profile_segment_row"):
                self.profile_segment_row.set_subtitle(
                    translate(self.language, "security_profile_description")
                )
            self._sync_profile_buttons()
            self._update_overview_summary()
            return
        seccomp = self.chk_seccomp.get_active()
        network = self.chk_net.get_active()
        audio = self.chk_audio.get_active()
        shared_folder = self.chk_share.get_active()
        overlayfs = (
            hasattr(self, "chk_experimental_writable")
            and self.chk_experimental_writable.get_active()
        )
        experimental_sudo = (
            hasattr(self, "chk_experimental_sudo")
            and self.chk_experimental_sudo.get_active()
        )
        clipboard_mode = self._current_clipboard_mode()
        profile = detect_active_security_profile(
            sandbox_mode=mode,
            seccomp=seccomp,
            network=network,
            audio=audio,
            shared_folder=shared_folder,
            overlayfs=overlayfs,
            experimental_sudo=experimental_sudo,
            clipboard_mode=clipboard_mode,
            strict_seccomp=self._current_strict_seccomp(),
            identity_mask=self._current_identity_mask(),
            quarantine_export=self._current_quarantine_export(),
            landlock=self._current_landlock(),
            non_dumpable=self._current_non_dumpable(),
            pids_max=self._current_pids_max(),
            disable_swap=self._current_disable_swap(),
            clipboard_max_bytes=self._current_clipboard_max_bytes(),
        )
        self.selected_profile = profile
        profile_name = translate(self.language, f"active_profile_{profile}")
        self.profile_badge.set_text(
            translate(self.language, "active_profile_badge", profile=profile_name)
        )
        self.active_profile_name = profile
        if hasattr(self, "profile_combo"):
            target_idx = (
                SECURITY_PROFILES.index(profile) + 1
                if profile in SECURITY_PROFILES
                else 0
            )
            prev_updating = self._updating_settings
            self._updating_settings = True
            try:
                if self.profile_combo.get_selected() != target_idx:
                    self.profile_combo.set_selected(target_idx)
            finally:
                self._updating_settings = prev_updating
            self.profile_combo.set_subtitle(
                translate(
                    self.language,
                    "security_profile_custom_hint"
                    if profile == "custom"
                    else "security_profile_description",
                )
            )
        clipboard_risky = clipboard_mode in (
            "guest_to_host",
            "bidirectional",
        )
        elevated_risk = (
            (not seccomp)
            or network
            or audio
            or shared_folder
            or overlayfs
            or experimental_sudo
            or clipboard_risky
        )
        if elevated_risk:
            self.profile_badge.remove_css_class("status-pill")
            self.profile_badge.add_css_class("warning-pill")
        else:
            self.profile_badge.remove_css_class("warning-pill")
            self.profile_badge.add_css_class("status-pill")
        if hasattr(self, "profile_segment_row"):
            self.profile_segment_row.set_subtitle(
                translate(
                    self.language,
                    "security_profile_custom_hint"
                    if profile == "custom"
                    else "security_profile_description",
                )
            )
        self._sync_profile_buttons()
        self._update_overview_summary()

    def _update_permission_availability(self):
        host_mode = self.sandbox_mode_combo.get_selected() == 0
        self._updating_settings = True
        try:
            if host_mode and self.chk_share.get_active():
                self.chk_share.set_active(False)
            if (
                host_mode
                and hasattr(self, "chk_experimental_writable")
                and self.chk_experimental_writable.get_active()
            ):
                self.chk_experimental_writable.set_active(False)
            if (
                host_mode
                and hasattr(self, "chk_experimental_sudo")
                and self.chk_experimental_sudo.get_active()
            ):
                self.chk_experimental_sudo.set_active(False)
        finally:
            self._updating_settings = False
        self.chk_share.set_sensitive(not host_mode)
        self.chk_share.set_subtitle(
            translate(
                self.language,
                "shared_folder_host_disabled"
                if host_mode
                else "shared_folder_description",
            )
        )
        if hasattr(self, "chk_experimental_writable"):
            self.chk_experimental_writable.set_sensitive(not host_mode)
            self.chk_experimental_writable.set_subtitle(
                translate(
                    self.language,
                    "experimental_writable_rootfs_host_disabled"
                    if host_mode
                    else "experimental_writable_rootfs_description",
                )
            )
        if hasattr(self, "chk_experimental_sudo"):
            self.chk_experimental_sudo.set_sensitive(not host_mode)
            self.chk_experimental_sudo.set_subtitle(
                translate(
                    self.language,
                    "experimental_sudo_host_disabled"
                    if host_mode
                    else "experimental_sudo_description",
                )
            )
        if hasattr(self, "clipboard_combo"):
            clip_mode = self._current_clipboard_mode()
            clip_risky = clip_mode in ("guest_to_host", "bidirectional")
            if clip_mode == "off":
                clip_desc_key = "clipboard_description_off"
            elif clip_mode == "host_to_guest":
                clip_desc_key = "clipboard_description_host_to_guest"
            else:
                clip_desc_key = "clipboard_description_risky"
            self.clipboard_combo.set_subtitle(translate(self.language, clip_desc_key))
            if hasattr(self, "clipboard_warning_badge"):
                self.clipboard_warning_badge.set_visible(clip_risky)
        self.sandbox_mode_combo.set_subtitle(
            translate(
                self.language,
                "sandbox_mode_host_detail"
                if host_mode
                else "sandbox_mode_rootfs_detail",
            )
        )
        selected_desktop = DESKTOP_ENVIRONMENTS[
            self.desktop_environment_combo.get_selected()
        ]
        if host_mode:
            desktop_label = translate(self.language, f"desktop_{selected_desktop}")
            desktop_installed = is_host_desktop_installed(selected_desktop)
            hint_key = (
                "desktop_host_installed_hint"
                if desktop_installed
                else "desktop_host_missing_hint"
            )
            self.desktop_environment_combo.set_subtitle(
                translate(self.language, hint_key, desktop=desktop_label)
            )
            if hasattr(self, "host_mode_notice"):
                notice_key = (
                    "host_mode_overview_notice"
                    if desktop_installed
                    else "host_mode_overview_fallback_notice"
                )
                self.host_mode_notice.set_text(
                    translate(self.language, notice_key, desktop=desktop_label)
                )
                self.host_mode_notice.set_visible(True)
        else:
            self.desktop_environment_combo.set_subtitle(
                translate(self.language, "desktop_environment_description")
            )
            if hasattr(self, "host_mode_notice"):
                self.host_mode_notice.set_visible(False)
        seccomp_active = self.chk_seccomp.get_active()
        if hasattr(self, "seccomp_warning_badge"):
            self.seccomp_warning_badge.set_visible(not seccomp_active)
        self.chk_seccomp.set_subtitle(
            translate(
                self.language,
                "seccomp_description" if seccomp_active else "seccomp_disabled_warning",
            )
        )
        if hasattr(self, "chk_strict_seccomp"):
            net_active = self.chk_net.get_active()
            strict_blocked = net_active or not seccomp_active
            self._updating_settings = True
            try:
                if strict_blocked:
                    if self._saved_strict_seccomp is None:
                        self._saved_strict_seccomp = (
                            self.chk_strict_seccomp.get_active()
                        )
                    if self.chk_strict_seccomp.get_active():
                        self.chk_strict_seccomp.set_active(False)
                    self.chk_strict_seccomp.set_sensitive(False)
                else:
                    self.chk_strict_seccomp.set_sensitive(True)
                    if self._saved_strict_seccomp is not None:
                        self.chk_strict_seccomp.set_active(
                            self._saved_strict_seccomp
                        )
                        self._saved_strict_seccomp = None
            finally:
                self._updating_settings = False
            self.chk_strict_seccomp.set_subtitle(
                translate(
                    self.language,
                    "strict_seccomp_net_note"
                    if net_active
                    else (
                        "seccomp_disabled_warning"
                        if not seccomp_active
                        else "strict_seccomp_description"
                    ),
                )
            )
        if hasattr(self, "chk_landlock"):
            sudo_active = (
                hasattr(self, "chk_experimental_sudo")
                and self.chk_experimental_sudo.get_active()
            )
            self._updating_settings = True
            try:
                if sudo_active:
                    if self._saved_landlock is None:
                        self._saved_landlock = self.chk_landlock.get_active()
                    if self.chk_landlock.get_active():
                        self.chk_landlock.set_active(False)
                    self.chk_landlock.set_sensitive(False)
                else:
                    self.chk_landlock.set_sensitive(True)
                    if self._saved_landlock is not None:
                        self.chk_landlock.set_active(self._saved_landlock)
                        self._saved_landlock = None
            finally:
                self._updating_settings = False
            self.chk_landlock.set_subtitle(
                translate(
                    self.language,
                    "landlock_sudo_disabled"
                    if sudo_active
                    else "landlock_lsm_description",
                )
            )
        if hasattr(self, "chk_quarantine_export"):
            overlap = (
                self.chk_share.get_active()
                and self.chk_quarantine_export.get_active()
            )
            base_desc = translate(self.language, "quarantine_export_description")
            if overlap:
                note = translate(self.language, "share_quarantine_overlap_note")
                self.chk_quarantine_export.set_subtitle(f"{base_desc} {note}")
            else:
                self.chk_quarantine_export.set_subtitle(base_desc)
        self._update_active_profile_display()

    def _set_theme(self, selected):
        scheme = (
            self.Adw.ColorScheme.DEFAULT,
            self.Adw.ColorScheme.FORCE_DARK,
            self.Adw.ColorScheme.FORCE_LIGHT,
        )[selected]
        self.Adw.StyleManager.get_default().set_color_scheme(scheme)

    def _update_resolution_hint(self):
        combo = getattr(self, "res_combo", None)
        if combo is None:
            return
        start_fullscreen = (
            hasattr(self, "chk_start_fullscreen")
            and self.chk_start_fullscreen.get_active()
        )
        combo.set_sensitive(not start_fullscreen)
        if start_fullscreen:
            combo.set_subtitle("")
            return
        requested = self._combo_value(combo)
        if requested and resolution_exceeds_workarea(requested, *self.screen_workarea):
            actual = fit_resolution_to_workarea(requested, *self.screen_workarea)
            combo.set_subtitle(
                translate(
                    self.language,
                    "resolution_workarea_hint",
                    requested=requested,
                    actual=actual,
                )
            )
        else:
            combo.set_subtitle("")

    def _toggle_window_fullscreen(self, *_args):
        if self.window.is_fullscreen():
            self.window.unfullscreen()
        else:
            self.window.fullscreen()

    def _sync_window_fullscreen_ui(self, *_args):
        btn = getattr(self, "btn_fullscreen", None)
        if btn is None:
            return
        is_full = self.window.is_fullscreen()
        btn.set_icon_name(
            "view-restore-symbolic" if is_full else "view-fullscreen-symbolic"
        )
        btn.set_tooltip_text(
            translate(
                self.language,
                "fullscreen_exit" if is_full else "fullscreen_enter",
            )
        )

    def _on_window_key_pressed(self, _ctrl, keyval, _keycode, _state):
        blocked_mods = (
            self.Gdk.ModifierType.CONTROL_MASK
            | self.Gdk.ModifierType.ALT_MASK
            | self.Gdk.ModifierType.SUPER_MASK
            | self.Gdk.ModifierType.SHIFT_MASK
        )
        if _state & blocked_mods:
            return False
        if keyval == self.Gdk.KEY_F11:
            self._toggle_window_fullscreen()
            return True
        if keyval == self.Gdk.KEY_Escape and self.window.is_fullscreen():
            focus = self.window.get_focus()
            if focus is not None and isinstance(focus, self.Gtk.Editable):
                return False
            self.window.unfullscreen()
            return True
        return False

    def _update_cpu_hint(self):
        row = getattr(self, "cpu_row", None)
        if row is None:
            return
        status = getattr(self, "_cpu_clamp_status", None)
        if status == "above_max":
            row.set_subtitle(
                translate(
                    self.language,
                    "cpu_limit_clamped_max",
                    max_val=self.max_cpu_count,
                )
            )
        elif status == "below_min":
            row.set_subtitle(
                translate(self.language, "cpu_limit_clamped_min", min_val=1)
            )
        elif status == "invalid":
            row.set_subtitle(
                translate(
                    self.language,
                    "cpu_limit_invalid",
                    min_val=1,
                    max_val=self.max_cpu_count,
                )
            )
        else:
            row.set_subtitle(
                translate(
                    self.language,
                    "cpu_description",
                    max_cpu=self.max_cpu_count,
                )
            )

    def _on_cpu_stepper_changed(self, _value, status):
        self._cpu_clamp_status = status
        self._update_cpu_hint()
        self._update_overview_summary()
        if not self._updating_settings:
            self._save_user_settings()

    def _on_ram_stepper_changed(self, _value, status):
        self._ram_clamp_status = status
        self._update_memory_hint()
        self._update_overview_summary()
        if not self._updating_settings:
            self._save_user_settings()

    def _update_memory_hint(self):
        row = getattr(self, "ram_row", None)
        stepper = getattr(self, "ram_stepper", None)
        if row is None or stepper is None:
            return
        selected_mb = int(stepper.get_value())
        total_mb = total_memory_mb()
        status = getattr(self, "_ram_clamp_status", None)
        if status == "above_max":
            row.set_subtitle(
                translate(
                    self.language,
                    "memory_limit_clamped_max",
                    max_val=self.ram_max_mb,
                )
            )
            return
        if status == "below_min":
            row.set_subtitle(
                translate(
                    self.language,
                    "memory_limit_clamped_min",
                    min_val=self.ram_min_mb,
                )
            )
            return
        if status == "invalid":
            row.set_subtitle(
                translate(
                    self.language,
                    "memory_limit_invalid",
                    min_val=self.ram_min_mb,
                    max_val=self.ram_max_mb,
                )
            )
            return
        warn_total = ram_mb_exceeds_safe_headroom(selected_mb)
        tmpfs_gib = f"{(total_mb / 2.0) / 1024.0:.1f}"
        if warn_total is not None:
            avail_mb = available_memory_mb() or warn_total
            row.set_subtitle(
                translate(
                    self.language,
                    "memory_mb_high_warning",
                    selected=selected_mb,
                    total=warn_total,
                    avail=min(warn_total, avail_mb),
                    tmpfs_gib=tmpfs_gib,
                )
            )
        else:
            row.set_subtitle(
                translate(
                    self.language,
                    "memory_mb_description",
                    total=total_mb,
                    tmpfs_gib=tmpfs_gib,
                )
            )

    def _on_resource_setting_changed(self, *_args):
        self._update_cpu_hint()
        self._update_memory_hint()
        self._update_resolution_hint()
        self._update_overview_summary()
        if not self._updating_settings:
            self._save_user_settings()

    def _save_user_settings(self):
        ram_mb = int(self.ram_stepper.get_value())
        ram_gb = max(1, (ram_mb + 1023) // 1024)
        settings = {
            "language": self.language,
            "theme": ("system", "dark", "light")[self._appearance_index],
            "cpu_limit": int(self.cpu_combo.get_value()),
            "ram_limit": ram_gb,
            "ram_limit_mb": ram_mb,
            "resolution": self._combo_value(self.res_combo),
            "start_fullscreen": (
                hasattr(self, "chk_start_fullscreen")
                and self.chk_start_fullscreen.get_active()
            ),
            "sandbox_mode": SANDBOX_MODES[self.sandbox_mode_combo.get_selected()],
            "desktop_environment": DESKTOP_ENVIRONMENTS[
                self.desktop_environment_combo.get_selected()
            ],
            "watchdog_enabled": self.watchdog_enabled,
            "session_report_enabled": bool(
                getattr(self, "session_report_enabled", False)
            ),
        }
        if not save_user_settings(settings):
            self.append_log(
                translate(self.language, "settings_save_failed"), is_error=True
            )
        else:
            self.user_settings = settings

    def _update_language(self):
        for widget, method, key in self.translatable:
            self._apply_bound_text(widget, method, translate(self.language, key))
        for widget, method, key, kwargs in getattr(self, "_ui_translatable", ()):
            self._apply_bound_text(
                widget, method, _ui_label(self.language, key, **kwargs)
            )
        self.window_title.set_title(translate(self.language, "app_title"))
        self.window_title.set_subtitle(translate(self.language, "subtitle"))
        self.navigation_button.set_label(translate(self.language, "navigation"))
        self._sync_window_fullscreen_ui()
        for key in ("overview", "resources", "permissions", "console", "settings", "about"):
            child = self.pages.get_child_by_name(key)
            self.pages.get_page(child).set_title(translate(self.language, key))
        self._refresh_settings_choices()
        self._update_cpu_hint()
        self._update_memory_hint()
        self._update_resolution_hint()
        self._update_permission_availability()
        self._update_status_labels()
        self._update_overview_summary()
        self._update_sidebar_footer()
        self._update_resource_monitor(self._status_data, resample_cpu=False)
        self._refresh_transfer_queue_ui()
        self._refresh_session_report_ui()
        self._sync_rootfs_mgmt_ui()

    def _sync_theme_class(self, *_args):
        manager = self.Adw.StyleManager.get_default()
        if manager.get_dark():
            self.window.remove_css_class("light")
        else:
            self.window.add_css_class("light")
        self._update_error_tag_color()

    def _update_error_tag_color(self):
        dark = self.Adw.StyleManager.get_default().get_dark()
        if hasattr(self, "error_tag"):
            self.error_tag.set_property("foreground", "#F87171" if dark else "#C5221F")
        if hasattr(self, "info_tag"):
            self.info_tag.set_property("foreground", "#60A5FA" if dark else "#0067C0")
        if hasattr(self, "warn_tag"):
            self.warn_tag.set_property("foreground", "#FBBF24" if dark else "#B25E09")
        if hasattr(self, "ok_tag"):
            self.ok_tag.set_property("foreground", "#3FB950" if dark else "#1E8E3E")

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
            if self.split_view.get_folded():
                self.split_view.set_visible_child(self.pages)
                self.navigation_button.set_active(True)

    def _on_split_collapsed(self, split_view, _property):
        folded = split_view.get_folded()
        self.navigation_button.set_visible(folded)
        if folded:
            self.navigation_button.set_active(
                split_view.get_visible_child() == self.pages
            )

    def _toggle_navigation_panel(self, button):
        if hasattr(self, "split_view") and self.split_view.get_folded():
            self.split_view.set_visible_child(
                self.pages if button.get_active() else self.sidebar_box
            )

    def _combo_value(self, row):
        if row is None:
            return None
        model = row.get_model()
        pos = row.get_selected()
        invalid_pos = getattr(
            getattr(self, "Gtk", None), "INVALID_LIST_POSITION", 4294967295
        )
        if (
            model is None
            or not isinstance(pos, int)
            or pos < 0
            or pos == invalid_pos
            or (hasattr(model, "get_n_items") and pos >= model.get_n_items())
        ):
            return None
        return model.get_string(pos)

    def _update_status_labels(self):
        status = self._status_data
        running = bool(status.get("running"))
        if running and (self._busy_starting or getattr(self, "_busy_importing", False)):
            self._busy_starting = False
            self._busy_importing = False
        unresponsive = bool(getattr(self, "_watchdog_unresponsive", False)) and running
        busy_importing = bool(getattr(self, "_busy_importing", False))
        reason_key = getattr(self, "_watchdog_reason_key", None) or "status_unresponsive"
        if self._busy_stopping:
            badge_key = "stopping_sandbox"
            badge_warn = True
        elif busy_importing and not running:
            badge_key = "status_importing"
            badge_warn = False
        elif self._busy_starting and not running:
            badge_key = "starting"
            badge_warn = False
        elif unresponsive:
            badge_key = reason_key
            badge_warn = True
        else:
            badge_key = "status_running" if running else "status_ready"
            badge_warn = False
        self.status_badge.set_text(translate(self.language, badge_key))
        if badge_warn:
            self.status_badge.remove_css_class("status-pill")
            self.status_badge.add_css_class("warning-pill")
            if hasattr(self, "status_dot"):
                self.status_dot.add_css_class("sb-status-dot-warn")
        else:
            self.status_badge.remove_css_class("warning-pill")
            self.status_badge.add_css_class("status-pill")
            if hasattr(self, "status_dot"):
                self.status_dot.remove_css_class("sb-status-dot-warn")
        if hasattr(self, "overview_status_title"):
            if self._busy_stopping:
                title_key = "overview_stopping_title"
            elif (self._busy_starting or busy_importing) and not running:
                title_key = "overview_starting_title"
            elif running:
                title_key = "overview_running_title"
            elif not (
                (self.sandbox_mode_combo.get_selected() == 0 and parse_host_mode_status(status)[0] is True)
                or (self.sandbox_mode_combo.get_selected() != 0 and status.get("rootfs_ok") is True)
            ):
                title_key = "overview_missing_title"
            else:
                title_key = "overview_ready_title"
            if unresponsive and not self._busy_stopping:
                self.overview_status_title.set_text(translate(self.language, reason_key))
            else:
                self.overview_status_title.set_text(_ui_label(self.language, title_key))
        if hasattr(self, "overview_footer"):
            version_text = getattr(self, "version", FALLBACK_APP_VERSION)
            if self._busy_stopping:
                footer_text = _ui_label(self.language, "overview_footer_stopping")
            elif (self._busy_starting or busy_importing) and not running:
                footer_text = _ui_label(self.language, "overview_footer_starting")
            elif unresponsive:
                footer_text = _ui_label(
                    self.language,
                    "overview_footer_unresponsive",
                    detail=translate(self.language, reason_key),
                )
            elif running:
                parts = []
                disp = status.get("display")
                if isinstance(disp, str) and disp:
                    parts.append(f"{'Ekran' if self.language == 'tr' else 'Display'} {disp}")
                pid = status.get("child_pid") or status.get("core_pid")
                if pid:
                    parts.append(f"PID {pid}")
                res_val = status.get("resolution")
                if isinstance(res_val, str) and res_val:
                    parts.append(res_val)
                ram_val = status.get("ram_mb")
                if isinstance(ram_val, int) and ram_val > 0:
                    parts.append(f"{ram_val} MB RAM")
                detail_str = " · ".join(parts) if parts else translate(self.language, "status_running")
                footer_text = _ui_label(
                    self.language,
                    "overview_footer_running",
                    details=detail_str,
                )
            else:
                footer_text = _ui_label(
                    self.language, "overview_footer", version=version_text
                )
            self.overview_footer.set_text(footer_text)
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
        busy = (
            self._busy_starting
            or busy_importing
            or self._busy_installing
            or self._busy_stopping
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
            self.btn_start.remove_css_class("destructive-action")
            self.btn_start.add_css_class("suggested-action")
            self.btn_start.set_sensitive(False)
            self.btn_start.set_label(translate(self.language, "installing_rootfs"))
        elif running or self._busy_starting:
            self.btn_start.remove_css_class("suggested-action")
            self.btn_start.add_css_class("destructive-action")
            self.btn_start.set_sensitive(not self._busy_stopping)
            self.btn_start.set_label(translate(self.language, "stop"))
        elif self._busy_stopping:
            self.btn_start.remove_css_class("suggested-action")
            self.btn_start.add_css_class("destructive-action")
            self.btn_start.set_sensitive(False)
            self.btn_start.set_label(translate(self.language, "stop"))
        elif (host_mode and not host_mode_ready) or (
            not host_mode and not rootfs_ready
        ):
            self.btn_start.remove_css_class("destructive-action")
            self.btn_start.add_css_class("suggested-action")
            self.btn_start.set_sensitive(False)
            self.btn_start.set_label(translate(self.language, "start"))
        else:
            self.btn_start.remove_css_class("destructive-action")
            self.btn_start.add_css_class("suggested-action")
            self.btn_start.set_sensitive(True)
            self.btn_start.set_label(translate(self.language, "start"))
        self.btn_import_file.set_label(
            translate(
                self.language,
                "import_file_importing" if busy_importing else "import_add_files",
            )
        )
        self.btn_import_file.set_sensitive(
            not busy
            and not running
            and ((host_mode and host_mode_ready) or (not host_mode and rootfs_ready))
        )
        self._refresh_transfer_queue_ui()
        self._sync_rootfs_mgmt_ui()

    def _log_cgroup_diagnostic(self, cgroup_error):
        if (
            cgroup_error == self._last_cgroup_error
            and self.language == self._last_cgroup_error_language
        ):
            return
        self._last_cgroup_error = cgroup_error
        self._last_cgroup_error_language = self.language
        if cgroup_error and hasattr(self, "console_view"):
            self.append_log(
                translate(self.language, "cgroup_telemetry_error", reason=cgroup_error),
                is_error=True,
            )

    def _update_resource_monitor(self, status, resample_cpu=True):
        unavailable = translate(self.language, "resource_unavailable")
        if not status.get("running"):
            self.cpu_usage_value.set_text(unavailable)
            self.memory_usage_value.set_text(unavailable)
            if hasattr(self, "pids_usage_value"):
                self.pids_usage_value.set_text(unavailable)
            self._last_cpu_sample = None
            self._last_cpu_display = None
            self._last_cgroup_error = None
            self._last_cgroup_error_language = None
            return

        cgroup_error = status.get("cgroup_error")
        cgroup_failed = bool(cgroup_error) or status.get("cgroup_ok") is False
        cgroup_unavailable = translate(self.language, "resource_cgroup_unavailable")
        self._log_cgroup_diagnostic(cgroup_error)

        memory_text = format_memory_usage(status.get("memory_usage_bytes"))
        self.memory_usage_value.set_text(
            memory_text or (cgroup_unavailable if cgroup_failed else unavailable)
        )
        if hasattr(self, "pids_usage_value"):
            pids_cur = status.get("pids_current")
            pids_lim = status.get("pids_max")
            if type(pids_cur) is int and isinstance(pids_lim, str) and pids_lim:
                self.pids_usage_value.set_text(f"{pids_cur} / {pids_lim}")
            elif type(pids_cur) is int:
                self.pids_usage_value.set_text(str(pids_cur))
            else:
                self.pids_usage_value.set_text(
                    cgroup_unavailable if cgroup_failed else unavailable
                )

        current_usec = status.get("cpu_usage_usec")
        if type(current_usec) is not int:
            self.cpu_usage_value.set_text(
                cgroup_unavailable if cgroup_failed else unavailable
            )
            self._last_cpu_sample = None
            self._last_cpu_display = None
            return

        if not resample_cpu:
            if getattr(self, "_last_cpu_display", None):
                self.cpu_usage_value.set_text(self._last_cpu_display)
            else:
                self.cpu_usage_value.set_text(
                    translate(self.language, "resource_sampling")
                )
            return

        percent, next_sample, hold_previous = next_cpu_sample_state(
            current_usec,
            time.monotonic(),
            getattr(self, "_last_cpu_sample", None),
            status.get("cpu_cores"),
        )
        self._last_cpu_sample = next_sample
        if hold_previous and getattr(self, "_last_cpu_display", None):
            self.cpu_usage_value.set_text(self._last_cpu_display)
        elif percent is not None:
            display = f"{percent:.1f}%"
            self._last_cpu_display = display
            self.cpu_usage_value.set_text(display)
        else:
            self.cpu_usage_value.set_text(translate(self.language, "resource_sampling"))
        tracker = getattr(self, "_session_report_tracker", None)
        if tracker is not None:
            tracker.record_telemetry_sample(status, cpu_percent=percent)

    def _on_primary_action_clicked(self, widget):
        running = bool(getattr(self, "_status_data", {}).get("running"))
        if running or self._busy_starting:
            self._stop_sandbox(widget)
        else:
            self.on_start_sandbox(widget)

    def _stop_clipboard_bridge(self, log_stop=False):
        bridge = getattr(self, "_clipboard_bridge", None)
        self._clipboard_bridge = None
        if bridge is not None:
            bridge.stop()
            if log_stop:
                self.append_log(translate(self.language, "clipboard_bridge_stopped"))

    def _on_clipboard_bridge_event(self, event_key, payload):
        def _log():
            if getattr(self, "_closing", False) or not hasattr(self, "console_view"):
                return False
            self.append_log(translate(self.language, event_key, **payload), is_error=True)
            return False

        if hasattr(self, "GLib") and hasattr(self.GLib, "idle_add"):
            self.GLib.idle_add(_log)
        else:
            _log()

    def _sync_clipboard_bridge(self, status):
        running = isinstance(status, dict) and status.get("running") is True
        mode = self._current_clipboard_mode()
        max_bytes = self._current_clipboard_max_bytes()
        if not running or mode == "off":
            self._stop_clipboard_bridge(log_stop=getattr(self, "_clipboard_bridge", None) is not None)
            return
        guest_display = status.get("display")
        if not guest_display:
            return
        current = getattr(self, "_clipboard_bridge", None)
        if (
            current is not None
            and current.mode == mode
            and current.guest_display == guest_display
            and current.max_bytes == max_bytes
        ):
            return
        self._stop_clipboard_bridge()
        tool_name, tool_path = detect_clipboard_tool()
        if not tool_name or not tool_path:
            if not getattr(self, "_clipboard_missing_warned", False):
                self._clipboard_missing_warned = True
                self.append_log(
                    translate(self.language, "clipboard_tool_missing"),
                    is_error=True,
                )
            return
        guest_xauth = os.path.join(get_runtime_dir(), "Xauthority")
        bridge = TextClipboardBridge(
            mode=mode,
            guest_display=guest_display,
            guest_xauthority=guest_xauth if os.path.isfile(guest_xauth) else None,
            tool_name=tool_name,
            tool_path=tool_path,
            max_bytes=max_bytes,
            on_event=self._on_clipboard_bridge_event,
        )
        if bridge.start():
            self._clipboard_bridge = bridge
            self.append_log(
                translate(
                    self.language,
                    "clipboard_bridge_started",
                    mode=translate(self.language, f"clipboard_mode_{mode}"),
                    tool=tool_name,
                    display=guest_display,
                )
            )

    def _stop_sandbox(self, *_args):
        if self._busy_stopping:
            return
        self._stop_requested = True
        self._stop_clipboard_bridge(log_stop=getattr(self, "_clipboard_bridge", None) is not None)
        core_bin = resolve_bin("safebox-core")
        if not os.path.isfile(core_bin) or not os.access(core_bin, os.X_OK):
            self.append_log(translate(self.language, "core_binary_missing"), is_error=True)
            return
        self._busy_stopping = True
        self._last_idle_fingerprint = None
        self._update_status_labels()
        self._schedule_status_poll(ACTIVE_POLL_INTERVAL_SECONDS)
        self.append_log(translate(self.language, "stopping_sandbox"))
        stop_launch_id = getattr(self, "_launch_id", 0)

        def stop_thread():
            rc, out, err = 1, "", ""
            try:
                result = subprocess.run(
                    [core_bin, "stop"],
                    capture_output=True,
                    text=True,
                    timeout=15,
                    check=False,
                )
                rc, out, err = result.returncode, result.stdout, result.stderr
                lock = getattr(self, "_proc_lock", None)
                if lock is not None:
                    with lock:
                        pending_proc = getattr(self, "_sandbox_proc", None)
                else:
                    pending_proc = getattr(self, "_sandbox_proc", None)
                if pending_proc is not None and pending_proc.poll() is None:
                    try:
                        pending_proc.terminate()
                    except OSError:
                        pass
            except Exception as error:
                err = str(error)
            finally:
                self.GLib.idle_add(
                    self._finish_stop_sandbox, rc, out, err, stop_launch_id
                )

        threading.Thread(target=stop_thread, daemon=True).start()

    def _finish_stop_sandbox(self, exit_code, stdout, stderr, stop_launch_id=None):
        if getattr(self, "_closing", False):
            return False
        self._busy_stopping = False
        if exit_code == 0:
            if (
                stop_launch_id is None
                or getattr(self, "_launch_id", 0) == stop_launch_id
            ):
                self._busy_starting = False
                self._busy_importing = False
                self._sandbox_proc = None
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
                    reason=stderr.strip()
                    or stdout.strip()
                    or translate(self.language, "unknown_error"),
                ),
                is_error=True,
            )
        self.refresh_status()
        return False

    def _install_import_drop_target(self, widget):
        Gtk = getattr(self, "Gtk", None)
        Gdk = getattr(self, "Gdk", None)
        if Gtk is None or Gdk is None or not hasattr(Gtk, "DropTarget"):
            return
        file_list_type = getattr(Gdk, "FileList", None)
        if file_list_type is None:
            return
        drop_target = Gtk.DropTarget.new(file_list_type, Gdk.DragAction.COPY)

        def on_enter(_target, _x, _y):
            widget.add_css_class("sb-drop-zone-active")
            return Gdk.DragAction.COPY

        def on_leave(_target):
            widget.remove_css_class("sb-drop-zone-active")

        def on_drop(_target, value, _x, _y):
            widget.remove_css_class("sb-drop-zone-active")
            paths = []
            if value is not None and hasattr(value, "get_files"):
                for gfile in value.get_files() or ():
                    path = gfile.get_path() if hasattr(gfile, "get_path") else None
                    if path:
                        paths.append(path)
                    else:
                        self.append_log(
                            translate(self.language, "import_file_local_error"),
                            is_error=True,
                        )
            if paths:
                self._enqueue_import_paths(paths)
                return True
            return False

        drop_target.connect("enter", on_enter)
        drop_target.connect("leave", on_leave)
        drop_target.connect("drop", on_drop)
        widget.add_controller(drop_target)

    def _schedule_transfer_queue_refresh(self):
        if getattr(self, "_closing", False):
            return
        if hasattr(self, "GLib") and hasattr(self.GLib, "idle_add"):
            self.GLib.idle_add(self._refresh_transfer_queue_ui)

    def _enqueue_import_paths(self, paths):
        if not paths:
            return
        running = bool(getattr(self, "_status_data", {}).get("running"))
        added_ids = self._transfer_queue.enqueue_paths(paths, running=running)
        if not added_ids:
            return
        added_set = set(added_ids)
        for item in self._transfer_queue.snapshot():
            if item["item_id"] in added_set and item["status"] == "rejected":
                reason = translate(
                    self.language,
                    item["error_key"] or "import_file_invalid_error",
                    **item["error_values"],
                )
                self.append_log(
                    f"[UYARI] {item['display_name']}: {reason}"
                    if self.language == "tr"
                    else f"[WARN] {item['display_name']}: {reason}",
                    is_error=True,
                )
        self._refresh_transfer_queue_ui()

    def enqueue_cli_import_paths(self, paths):
        """Safely enqueue file paths supplied via CLI (--import / Open with SafeBox)."""
        cleaned = [p for p in (paths or ()) if isinstance(p, str) and p]
        if not cleaned:
            return
        self.append_log(
            translate(self.language, "import_cli_enqueued", count=len(cleaned))
        )
        if hasattr(self, "nav_list") and hasattr(self, "nav_rows") and len(self.nav_rows) > 2:
            self.nav_list.select_row(self.nav_rows[2])
        self._enqueue_import_paths(cleaned)

    def _refresh_transfer_queue_ui(self):
        if getattr(self, "_closing", False):
            return False
        list_box = getattr(self, "import_queue_list", None)
        summary_lbl = getattr(self, "import_queue_summary_label", None)
        if list_box is None or summary_lbl is None:
            return False
        items = self._transfer_queue.snapshot()
        counts = self._transfer_queue.counts()
        busy_queue = self._transfer_queue.is_busy()
        ready_count = counts["completed"]
        pending_count = counts["pending"] + counts["copying"]
        rejected_count = counts["rejected"] + counts["error"]

        if not items:
            summary_lbl.set_text(translate(self.language, "import_queue_empty"))
            list_box.set_visible(False)
        else:
            summary_lbl.set_text(
                translate(
                    self.language,
                    "import_queue_summary",
                    ready=ready_count,
                    pending=pending_count,
                    rejected=rejected_count,
                )
            )
            list_box.set_visible(True)

        if hasattr(self, "btn_import_cancel"):
            self.btn_import_cancel.set_visible(busy_queue)
            self.btn_import_cancel.set_sensitive(busy_queue)
        if hasattr(self, "btn_import_clear"):
            self.btn_import_clear.set_visible(bool(items))
            self.btn_import_clear.set_sensitive(not self._is_busy())
        if hasattr(self, "btn_import_start"):
            running = bool(getattr(self, "_status_data", {}).get("running"))
            self.btn_import_start.set_visible(ready_count > 0)
            self.btn_import_start.set_label(
                translate(self.language, "import_start_with_files", count=ready_count)
            )
            self.btn_import_start.set_sensitive(
                ready_count > 0 and not busy_queue and not self._is_busy() and not running
            )

        child = list_box.get_first_child()
        while child is not None:
            nxt = child.get_next_sibling()
            list_box.remove(child)
            child = nxt

        Gtk = self.Gtk
        for item in items:
            row = Gtk.ListBoxRow()
            row.set_activatable(False)
            row.set_selectable(False)
            outer = Gtk.Box(orientation=Gtk.Orientation.VERTICAL, spacing=6)

            top = Gtk.Box(orientation=Gtk.Orientation.HORIZONTAL, spacing=8)
            name_lbl = Gtk.Label(label=item["display_name"], xalign=0)
            name_lbl.add_css_class("sb-card-title")
            name_lbl.set_hexpand(True)
            top.append(name_lbl)

            status_key = f"import_status_{item['status']}"
            pill = Gtk.Label(label=translate(self.language, status_key))
            pill.add_css_class("sb-transfer-pill")
            pill.add_css_class(f"sb-transfer-{item['status']}")
            pill.set_valign(Gtk.Align.CENTER)
            top.append(pill)

            item_id = item["item_id"]
            rm_btn = Gtk.Button(
                label=translate(
                    self.language,
                    "import_cancel_transfer"
                    if item["status"] in ("pending", "copying")
                    else "import_remove_item",
                )
            )
            rm_btn.add_css_class("sb-outline")
            rm_btn.set_valign(Gtk.Align.CENTER)
            if item["status"] in ("pending", "copying"):
                rm_btn.connect(
                    "clicked", lambda _b, iid=item_id: self._transfer_queue.cancel_item(iid)
                )
            else:
                rm_btn.connect(
                    "clicked", lambda _b, iid=item_id: self._transfer_queue.remove_item(iid)
                )
            top.append(rm_btn)
            outer.append(top)

            sha_full = item["sha256"]
            if sha_full:
                sha_short = f"{sha_full[:12]}…"
            elif item["status"] in ("pending", "copying"):
                sha_short = translate(self.language, "import_sha_pending")
            else:
                sha_short = translate(self.language, "import_sha_unavailable")
            meta_lbl = Gtk.Label(
                label=translate(
                    self.language,
                    "import_meta_line",
                    mime=item["mime_type"],
                    size=format_file_size(item["size_bytes"]),
                    sha256=sha_short,
                ),
                xalign=0,
                wrap=True,
            )
            meta_lbl.add_css_class("sb-card-subtitle")
            if sha_full:
                meta_lbl.set_tooltip_text(f"SHA-256: {sha_full}")
            outer.append(meta_lbl)

            if item["status"] in ("pending", "copying", "completed"):
                bar = Gtk.ProgressBar()
                bar.set_fraction(max(0.0, min(1.0, float(item["progress"]))))
                outer.append(bar)

            if item["error_key"]:
                err_lbl = Gtk.Label(
                    label=translate(
                        self.language, item["error_key"], **item["error_values"]
                    ),
                    xalign=0,
                    wrap=True,
                )
                err_lbl.add_css_class("sb-card-subtitle")
                outer.append(err_lbl)

            row.set_child(outer)
            list_box.append(row)
        return False

    def _on_cancel_transfers_clicked(self, *_args):
        self._transfer_queue.cancel_all()
        self._refresh_transfer_queue_ui()

    def _on_clear_transfer_queue_clicked(self, *_args):
        self._transfer_queue.clear()
        self._refresh_transfer_queue_ui()

    def _on_start_with_queued_files(self, *_args):
        if self._transfer_queue.is_busy():
            self.append_log(
                translate(self.language, "import_queue_busy_error"), is_error=True
            )
            return
        staged = self._transfer_queue.ready_staged_paths()
        if staged:
            self.on_start_sandbox(None, staged)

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
        if hasattr(chooser, "set_select_multiple"):
            chooser.set_select_multiple(True)
        chooser.connect("response", self._on_import_file_response)
        self._import_file_dialog = chooser
        chooser.show()

    def _on_import_file_response(self, dialog, response):
        self._import_file_dialog = None
        if response != self.Gtk.ResponseType.ACCEPT:
            return
        paths = []
        if hasattr(dialog, "get_files"):
            files_model = dialog.get_files()
            if files_model is not None and hasattr(files_model, "get_n_items"):
                for idx in range(files_model.get_n_items()):
                    gfile = files_model.get_item(idx)
                    path = gfile.get_path() if gfile is not None and hasattr(gfile, "get_path") else None
                    if path:
                        paths.append(path)
                    else:
                        self.append_log(
                            translate(self.language, "import_file_local_error"),
                            is_error=True,
                        )
        if not paths and hasattr(dialog, "get_file"):
            selected = dialog.get_file()
            file_path = selected.get_path() if selected is not None else None
            if file_path:
                paths.append(file_path)
            else:
                self.append_log(
                    translate(self.language, "import_file_local_error"), is_error=True
                )
        if paths:
            self._enqueue_import_paths(paths)

    def _refresh_session_report_ui(self):
        lbl = getattr(self, "session_report_summary_label", None)
        btn_json = getattr(self, "btn_export_report_json", None)
        btn_pdf = getattr(self, "btn_export_report_pdf", None)
        if lbl is None:
            return
        enabled = bool(getattr(self, "session_report_enabled", False))
        report = getattr(self, "_last_session_report", None)
        if not enabled and report is None:
            lbl.set_text(translate(self.language, "session_report_disabled_hint"))
        elif report is None:
            lbl.set_text(translate(self.language, "session_report_empty_hint"))
        else:
            session = report.get("session") or {}
            xfer = report.get("file_transfer_summary") or {}
            wd = report.get("watchdog_alerts") or {}
            prof = report.get("security_profile") or "none"
            prof_key = f"active_profile_{prof}"
            prof_label = translate(
                self.language,
                prof_key if prof in ("strict", "balanced", "dev", "custom", "none") else "active_profile_custom",
            )
            shut = session.get("shutdown_status") or "normal"
            shut_label = translate(
                self.language,
                f"report_shutdown_{shut}"
                if shut
                in ("active", "normal", "stopped_by_user", "unexpected_exit", "rootfs_missing", "already_running")
                else "report_shutdown_normal",
            )
            lbl.set_text(
                translate(
                    self.language,
                    "session_report_ready_summary",
                    profile=prof_label,
                    duration=session.get("duration_formatted") or "00:00",
                    imported=xfer.get("imported_count", 0),
                    quarantine=xfer.get("quarantine_exported_count", 0),
                    alerts=wd.get("total_count", 0),
                    shutdown=shut_label,
                )
            )
        can_export = report is not None
        if btn_json is not None:
            btn_json.set_sensitive(can_export)
        if btn_pdf is not None:
            btn_pdf.set_sensitive(can_export)

    def _choose_report_export_path(self, fmt):
        report = getattr(self, "_last_session_report", None)
        if report is None:
            return
        title_key = (
            "session_report_save_json_title"
            if fmt == "json"
            else "session_report_save_pdf_title"
        )
        chooser = self.Gtk.FileChooserNative.new(
            translate(self.language, title_key),
            self.window,
            self.Gtk.FileChooserAction.SAVE,
            translate(self.language, "session_report_save_btn"),
            translate(self.language, "cancel"),
        )
        if hasattr(chooser, "set_current_name"):
            chooser.set_current_name(f"safebox-session-report.{fmt}")
        chooser.connect(
            "response",
            lambda dialog, resp, target_fmt=fmt: self._on_report_export_response(
                dialog, resp, target_fmt
            ),
        )
        self._report_export_dialog = chooser
        chooser.show()

    def _sync_rootfs_mgmt_ui(self):
        if not hasattr(self, "rootfs_version_row"):
            return
        info = getattr(self, "_rootfs_info", None)
        running = bool(getattr(self, "_status_data", {}).get("running"))
        busy_any = self._is_busy() or bool(getattr(self, "_busy_rootfs_action", False))
        locked = running or (isinstance(info, dict) and bool(info.get("session_active")))

        if isinstance(info, dict):
            self.rootfs_version_row.set_subtitle(str(info.get("version") or "—"))
            self.rootfs_disk_row.set_subtitle(
                translate(
                    self.language,
                    "rootfs_mgmt_disk_summary",
                    rootfs=format_file_size(int(info.get("rootfs_bytes") or 0)),
                    cache=format_file_size(int(info.get("cache_bytes") or 0)),
                )
            )
            healthy = bool(info.get("healthy"))
            issues = info.get("issues") or []
            if healthy:
                self.rootfs_integrity_row.set_subtitle(
                    translate(self.language, "rootfs_mgmt_integrity_healthy")
                )
                self.rootfs_integrity_badge.set_text(
                    translate(self.language, "rootfs_mgmt_integrity_healthy")
                )
                self.rootfs_integrity_badge.remove_css_class("warning-pill")
                self.rootfs_integrity_badge.add_css_class("status-pill")
            else:
                issue_str = ", ".join(str(x) for x in issues) or "unknown"
                self.rootfs_integrity_row.set_subtitle(
                    translate(
                        self.language, "rootfs_mgmt_integrity_corrupt", issues=issue_str
                    )
                )
                self.rootfs_integrity_badge.set_text(
                    translate(self.language, "rootfs_missing")
                )
                self.rootfs_integrity_badge.remove_css_class("status-pill")
                self.rootfs_integrity_badge.add_css_class("warning-pill")

            present = info.get("components_present") or []
            pkg_count = info.get("package_count")
            pkg_text = (
                translate(self.language, "rootfs_mgmt_packages_count", count=pkg_count)
                if isinstance(pkg_count, int)
                else translate(self.language, "rootfs_mgmt_packages_na")
            )
            self.rootfs_components_row.set_subtitle(
                translate(
                    self.language,
                    "rootfs_mgmt_components_summary",
                    present=", ".join(present) if present else "—",
                    packages=pkg_text,
                )
            )
            backup_ok = bool(info.get("backup_available"))
        else:
            self.rootfs_version_row.set_subtitle("—")
            self.rootfs_disk_row.set_subtitle("—")
            unknown_txt = translate(self.language, "rootfs_mgmt_integrity_unknown")
            self.rootfs_integrity_row.set_subtitle(unknown_txt)
            self.rootfs_integrity_badge.set_text("—")
            self.rootfs_components_row.set_subtitle("—")
            backup_ok = False

        self.btn_rootfs_verify.set_sensitive(not busy_any)
        self.btn_rootfs_clean_cache.set_sensitive(not busy_any and not locked)
        self.btn_rootfs_rollback.set_sensitive(not busy_any and not locked and backup_ok)
        if not backup_ok and not locked:
            self.btn_rootfs_rollback.set_tooltip_text(
                translate(self.language, "rootfs_mgmt_no_backup")
            )
        else:
            self.btn_rootfs_rollback.set_tooltip_text(None)
        self.rootfs_active_lock_notice.set_visible(locked)
        if hasattr(self, "rootfs_progress_bar"):
            self.rootfs_progress_bar.set_visible(bool(getattr(self, "_busy_rootfs_action", False)))

    def _confirm_rootfs_mgmt_action(self, action):
        running = bool(getattr(self, "_status_data", {}).get("running"))
        if running or getattr(self, "_busy_rootfs_action", False):
            self.append_log(
                translate(self.language, "rootfs_mgmt_active_lock_notice"),
                is_error=True,
            )
            self._sync_rootfs_mgmt_ui()
            return
        if action == "clean-cache":
            title = translate(self.language, "rootfs_mgmt_clean_confirm_title")
            body = translate(self.language, "rootfs_mgmt_clean_confirm_body")
        else:
            title = translate(self.language, "rootfs_mgmt_rollback_confirm_title")
            body = translate(self.language, "rootfs_mgmt_rollback_confirm_body")
        window = getattr(self, "window", None)
        if window is not None and hasattr(self, "Adw") and hasattr(self.Adw, "MessageDialog"):
            dialog = self.Adw.MessageDialog.new(window, title, body)
            dialog.add_response("cancel", translate(self.language, "cancel"))
            dialog.add_response(
                "proceed", translate(self.language, "rootfs_mgmt_confirm_proceed")
            )
            dialog.set_response_appearance(
                "proceed", self.Adw.ResponseAppearance.DESTRUCTIVE
            )
            dialog.set_default_response("cancel")
            dialog.set_close_response("cancel")
            dialog.connect(
                "response",
                lambda _d, resp, act=action: (
                    self._run_rootfs_mgmt_action(act) if resp == "proceed" else None
                ),
            )
            dialog.present()
        else:
            self._run_rootfs_mgmt_action(action)

    def _run_rootfs_mgmt_action(self, action):
        if getattr(self, "_busy_rootfs_action", False):
            return
        running = bool(getattr(self, "_status_data", {}).get("running"))
        if action in ("clean-cache", "rollback") and running:
            self.append_log(
                translate(self.language, "rootfs_mgmt_active_lock_notice"),
                is_error=True,
            )
            self._sync_rootfs_mgmt_ui()
            return
        self._busy_rootfs_action = True
        if hasattr(self, "rootfs_progress_bar"):
            self.rootfs_progress_bar.set_fraction(0.25)
            self.rootfs_progress_bar.set_visible(True)
        if hasattr(self, "rootfs_action_status_label"):
            self.rootfs_action_status_label.set_text(
                translate(self.language, "rootfs_mgmt_working")
            )
            self.rootfs_action_status_label.set_visible(True)
        self._sync_rootfs_mgmt_ui()

        def worker():
            core_bin = resolve_bin("safebox-core")
            payload = None
            err = None
            try:
                res = subprocess.run(
                    [core_bin, "rootfs", action, "--json"],
                    stdin=subprocess.DEVNULL,
                    capture_output=True,
                    text=True,
                    timeout=60,
                    check=False,
                )
                raw = (res.stdout or "").strip()
                if raw:
                    payload = json.loads(raw)
                elif res.returncode != 0:
                    err = (res.stderr or "").strip() or f"exit code {res.returncode}"
            except Exception as exc:
                err = safe_display_text(exc, max_chars=240)
            info_after = None
            if action in ("clean-cache", "rollback"):
                try:
                    info_res = subprocess.run(
                        [core_bin, "rootfs", "info", "--json"],
                        stdin=subprocess.DEVNULL,
                        capture_output=True,
                        text=True,
                        timeout=30,
                        check=False,
                    )
                    if (info_res.stdout or "").strip():
                        info_after = json.loads(info_res.stdout.strip())
                except Exception:
                    pass
            if hasattr(self, "GLib") and hasattr(self.GLib, "idle_add"):
                self.GLib.idle_add(
                    self._finish_rootfs_mgmt_action, action, payload, err, info_after
                )

        threading.Thread(target=worker, daemon=True).start()

    def _finish_rootfs_mgmt_action(self, action, payload, err, info_after):
        self._busy_rootfs_action = False
        if getattr(self, "_closing", False):
            return False
        if hasattr(self, "rootfs_progress_bar"):
            self.rootfs_progress_bar.set_fraction(1.0)
            self.rootfs_progress_bar.set_visible(False)

        msg = ""
        is_error = False
        if err:
            is_error = True
            msg = translate(self.language, "rootfs_mgmt_action_failed", reason=err)
        elif action in ("info", "verify") and isinstance(payload, dict):
            self._rootfs_info = payload
            if payload.get("healthy"):
                msg = translate(self.language, "rootfs_mgmt_verify_ok")
            else:
                is_error = True
                issues = ", ".join(str(x) for x in (payload.get("issues") or []))
                msg = translate(
                    self.language, "rootfs_mgmt_verify_fail", issues=issues or "unknown"
                )
        elif action == "clean-cache" and isinstance(payload, dict):
            if isinstance(info_after, dict):
                self._rootfs_info = info_after
            if payload.get("ok"):
                msg = translate(
                    self.language,
                    "rootfs_mgmt_clean_ok",
                    items=int(payload.get("removed_items") or 0),
                    freed=format_file_size(int(payload.get("freed_bytes") or 0)),
                )
            else:
                is_error = True
                msg = translate(
                    self.language,
                    "rootfs_mgmt_action_failed",
                    reason=payload.get("error") or translate(self.language, "unknown_error"),
                )
        elif action == "rollback" and isinstance(payload, dict):
            if isinstance(info_after, dict):
                self._rootfs_info = info_after
            if payload.get("ok"):
                msg = translate(self.language, "rootfs_mgmt_rollback_ok")
            else:
                is_error = True
                msg = translate(
                    self.language,
                    "rootfs_mgmt_action_failed",
                    reason=payload.get("error") or translate(self.language, "unknown_error"),
                )

        if msg:
            if hasattr(self, "rootfs_action_status_label"):
                self.rootfs_action_status_label.set_text(msg)
                self.rootfs_action_status_label.set_visible(True)
            self.append_log(msg, is_error=is_error)
        self._sync_rootfs_mgmt_ui()
        return False

    def _on_report_export_response(self, dialog, response, fmt):
        self._report_export_dialog = None
        if response != self.Gtk.ResponseType.ACCEPT:
            return
        gfile = dialog.get_file() if hasattr(dialog, "get_file") else None
        dest_path = gfile.get_path() if gfile is not None and hasattr(gfile, "get_path") else None
        report = getattr(self, "_last_session_report", None)
        if not dest_path or report is None:
            return
        if fmt == "json":
            ok, err = export_session_report_json(report, dest_path)
        else:
            ok, err = export_session_report_pdf(report, dest_path, language=self.language)
        if ok:
            self.append_log(
                translate(self.language, "session_report_export_ok", fmt=fmt.upper())
            )
        else:
            self.append_log(
                translate(
                    self.language,
                    "session_report_export_err",
                    reason=err or translate(self.language, "unknown_error"),
                ),
                is_error=True,
            )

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
            tracker = getattr(self, "_session_report_tracker", None)
            if tracker is not None:
                tracker.record_watchdog_alert(state)
        elif prev_unresponsive and state == "healthy":
            self.append_log(translate(self.language, "watchdog_state_recovered"))

        prev_events = getattr(self, "_cgroup_event_counters", {})
        updated_events, new_events = detect_cgroup_event_deltas(status, prev_events)
        self._cgroup_event_counters = updated_events
        if enabled:
            _msg_to_alert = {
                "watchdog_event_pids_max": "pids_max",
                "watchdog_event_mem_high": "memory_high",
                "watchdog_event_mem_max": "memory_max",
                "watchdog_event_mem_oom": "memory_oom",
                "watchdog_event_mem_oom_kill": "memory_oom_kill",
            }
            tracker = getattr(self, "_session_report_tracker", None)
            for msg_key, delta, total in new_events:
                self.append_log(
                    translate(self.language, msg_key, delta=delta, total=total),
                    is_error=True,
                )
                if tracker is not None and msg_key in _msg_to_alert:
                    tracker.record_watchdog_alert(_msg_to_alert[msg_key], count=delta)

    def _is_busy(self):
        return bool(
            getattr(self, "_busy_starting", False)
            or getattr(self, "_busy_importing", False)
            or getattr(self, "_busy_installing", False)
            or getattr(self, "_busy_stopping", False)
        )

    def _current_idle_fingerprint(self):
        status = getattr(self, "_status_data", None)
        rootfs_path = (
            status.get("rootfs_path")
            if isinstance(status, dict) and status.get("rootfs_path")
            else "/var/lib/safebox/rootfs"
        )
        return idle_runtime_fingerprint(get_runtime_dir(), rootfs_path)

    def _cancel_status_poll(self):
        source_id = getattr(self, "_poll_source_id", None)
        self._poll_source_id = None
        self._poll_interval_secs = None
        if source_id is not None and hasattr(self, "GLib") and hasattr(self.GLib, "source_remove"):
            try:
                self.GLib.source_remove(source_id)
            except Exception:
                pass

    def _cancel_update_checks(self):
        for attr in ("_update_init_source_id", "_update_poll_source_id"):
            source_id = getattr(self, attr, None)
            setattr(self, attr, None)
            if (
                source_id is not None
                and hasattr(self, "GLib")
                and hasattr(self.GLib, "source_remove")
            ):
                try:
                    self.GLib.source_remove(source_id)
                except Exception:
                    pass

    def _apply_update_status_css(self, widget, status):
        if widget is None:
            return
        if hasattr(widget, "remove_css_class"):
            widget.remove_css_class("sb-update-current")
            widget.remove_css_class("sb-update-outdated")
        if hasattr(widget, "add_css_class"):
            if status == "up_to_date":
                widget.add_css_class("sb-update-current")
            elif status == "outdated":
                widget.add_css_class("sb-update-outdated")

    def _sync_update_status_widgets(self):
        status = getattr(self, "_update_status", "offline")
        latest = getattr(self, "_latest_version", None)
        checking = bool(getattr(self, "_update_check_in_progress", False)) or status == "checking"
        installing = bool(getattr(self, "_update_install_in_progress", False))
        effective_status = "checking" if checking else status

        status_key_map = {
            "checking": "update_status_checking",
            "up_to_date": "update_status_up_to_date",
            "outdated": "update_status_outdated",
            "offline": "update_status_offline",
            "check_failed": "update_status_check_failed",
        }
        short_status_text = translate(
            self.language, status_key_map.get(effective_status, "update_status_offline")
        )
        tooltip_text = (
            _ui_label(
                self.language,
                "sidebar_footer_update_tooltip",
                latest=latest,
            )
            if effective_status == "outdated" and latest
            else None
        )

        footer_status = getattr(self, "sidebar_footer_status", None)
        if hasattr(self, "sidebar_footer"):
            if footer_status is not None:
                self.sidebar_footer.set_text(f"v{self.version} · ")
                footer_status.set_text(short_status_text)
                self._apply_update_status_css(footer_status, effective_status)
                target_box = getattr(self, "sidebar_footer_box", self.sidebar_footer)
                if hasattr(target_box, "set_tooltip_text"):
                    target_box.set_tooltip_text(tooltip_text)
                self.sidebar_footer.set_tooltip_text(tooltip_text)
                footer_status.set_tooltip_text(tooltip_text)
            else:
                key_map = {
                    "checking": "sidebar_footer_checking",
                    "up_to_date": "sidebar_footer_up_to_date",
                    "outdated": "sidebar_footer_outdated",
                    "offline": "sidebar_footer_offline",
                    "check_failed": "sidebar_footer_check_failed",
                }
                self.sidebar_footer.set_text(
                    _ui_label(
                        self.language,
                        key_map.get(effective_status, "sidebar_footer_offline"),
                        version=self.version,
                    )
                )
                self._apply_update_status_css(self.sidebar_footer, effective_status)
                self.sidebar_footer.set_tooltip_text(tooltip_text)

        about_row = getattr(self, "about_version_row", None)
        if about_row is not None:
            if effective_status == "outdated" and latest:
                detail_status = translate(
                    self.language, "update_status_outdated_latest", latest=latest
                )
            else:
                detail_status = short_status_text
            about_row.set_subtitle(f"{self.version} · {detail_status}")

        about_badge = getattr(self, "btn_update_status_badge", None)
        if about_badge is not None:
            about_badge.set_text(short_status_text)
            self._apply_update_status_css(about_badge, effective_status)

        integrity_row = getattr(self, "about_integrity_row", None)
        if integrity_row is not None:
            sig_readiness, _pk, _ms = get_signature_verification_readiness()
            integrity_row.set_subtitle(
                translate(self.language, f"update_integrity_status_{sig_readiness}")
            )

        check_btn = getattr(self, "btn_check_updates", None)
        if check_btn is not None:
            check_btn.set_sensitive(not checking and not installing)

        apply_btn = getattr(self, "btn_apply_update", None)
        if apply_btn is not None:
            show_update = (status == "outdated" and not checking) or installing
            apply_btn.set_visible(show_update)
            apply_btn.set_sensitive(not checking and not installing)
            apply_btn.set_label(
                translate(
                    self.language,
                    "update_installing_btn" if installing else "update_apply_btn",
                )
            )

    def _update_sidebar_footer(self):
        self._sync_update_status_widgets()

    def _schedule_update_checks(self):
        if getattr(self, "_closing", False):
            return
        if os.environ.get("SAFEBOX_DISABLE_UPDATE_CHECK") == "1":
            self._update_status = "offline"
            self._latest_version = None
            self._update_sidebar_footer()
            return
        if not hasattr(self, "GLib") or not hasattr(self.GLib, "timeout_add_seconds"):
            return
        self._cancel_update_checks()
        self._update_status = "checking"
        self._update_sidebar_footer()
        self._update_init_source_id = self.GLib.timeout_add_seconds(
            _UPDATE_CHECK_INITIAL_DELAY_SECONDS, self._trigger_initial_update_check
        )
        self._update_poll_source_id = self.GLib.timeout_add_seconds(
            _UPDATE_CHECK_INTERVAL_SECONDS, self._trigger_periodic_update_check
        )

    def _trigger_initial_update_check(self):
        self._update_init_source_id = None
        if getattr(self, "_closing", False):
            return False
        self._run_update_check_async()
        return False

    def _trigger_periodic_update_check(self):
        if getattr(self, "_closing", False):
            self._update_poll_source_id = None
            return False
        self._run_update_check_async()
        return True

    def _on_manual_update_check_clicked(self, *_args):
        if getattr(self, "_closing", False):
            return
        if getattr(self, "_update_check_in_progress", False) or getattr(
            self, "_update_install_in_progress", False
        ):
            return
        self._update_status = "checking"
        self._sync_update_status_widgets()
        self._run_update_check_async()

    def _run_update_check_async(self):
        if (
            getattr(self, "_closing", False)
            or getattr(self, "_update_check_in_progress", False)
            or getattr(self, "_update_install_in_progress", False)
        ):
            return
        self._update_check_in_progress = True
        self._sync_update_status_widgets()

        def worker():
            latest = None
            failure_kind = "offline"
            try:
                latest, failure_kind = fetch_latest_release_info(
                    timeout=_UPDATE_CHECK_TIMEOUT_SECONDS
                )
            except Exception:
                latest = None
                failure_kind = "check_failed"
            if hasattr(self, "GLib") and hasattr(self.GLib, "idle_add"):
                self.GLib.idle_add(
                    self._apply_update_check_result, latest, failure_kind
                )

        threading.Thread(target=worker, daemon=True).start()

    def _apply_update_check_result(self, latest_version, failure_kind=None):
        self._update_check_in_progress = False
        if getattr(self, "_closing", False):
            return False
        if not latest_version:
            self._update_status = (
                "check_failed" if failure_kind == "check_failed" else "offline"
            )
            self._latest_version = None
        else:
            cmp_result = compare_versions(self.version, latest_version)
            if cmp_result == "outdated":
                self._update_status = "outdated"
                self._latest_version = latest_version
            elif cmp_result == "up_to_date":
                self._update_status = "up_to_date"
                self._latest_version = latest_version
            else:
                self._update_status = "check_failed"
                self._latest_version = None
        self._update_sidebar_footer()
        return False

    def _open_releases_page(self):
        window = getattr(self, "window", None)
        if hasattr(self, "Gtk") and hasattr(self.Gtk, "show_uri"):
            timestamp = 0
            if hasattr(self, "Gdk") and hasattr(self.Gdk, "CURRENT_TIME"):
                timestamp = self.Gdk.CURRENT_TIME
            try:
                self.Gtk.show_uri(window, _GITHUB_RELEASES_PAGE_URL, timestamp)
                return
            except Exception:
                pass

    def _present_simple_message_dialog(self, title, body, is_error=False):
        if getattr(self, "_closing", False):
            return
        window = getattr(self, "window", None)
        if window is None:
            self.append_log(safe_display_text(f"{title}: {body}", max_chars=1600), is_error=is_error)
            return
        if hasattr(self, "Adw") and hasattr(self.Adw, "MessageDialog"):
            dialog = self.Adw.MessageDialog.new(window, title, body)
            dialog.add_response("close", translate(self.language, "close"))
            dialog.set_default_response("close")
            dialog.set_close_response("close")
            dialog.present()
            return
        if hasattr(self, "Gtk") and hasattr(self.Gtk, "MessageDialog"):
            msg_type = (
                self.Gtk.MessageType.ERROR if is_error else self.Gtk.MessageType.INFO
            )
            dialog = self.Gtk.MessageDialog(
                transient_for=window,
                modal=True,
                message_type=msg_type,
                buttons=self.Gtk.ButtonsType.CLOSE,
                text=title,
                secondary_text=body,
            )
            dialog.connect("response", lambda d, *_a: d.destroy())
            dialog.present()

    def _on_apply_update_clicked(self, *_args):
        if getattr(self, "_closing", False):
            return
        if getattr(self, "_update_install_in_progress", False) or getattr(
            self, "_update_check_in_progress", False
        ):
            return
        if getattr(self, "_update_status", None) != "outdated":
            return
        latest = getattr(self, "_latest_version", None)
        if not latest:
            return

        install_kind, detail = _detect_install_method()
        if install_kind == "snap":
            self._present_simple_message_dialog(
                translate(self.language, "update_info_title"),
                translate(self.language, "update_info_snap"),
            )
            return

        deb_target = match_deb_distro_target() if install_kind == "deb" else None
        if install_kind == "other" or (install_kind == "deb" and not deb_target):
            reason = (
                _detect_host_os_name()
                if install_kind == "deb"
                else safe_display_text(detail, max_chars=120)
            )
            self._present_open_releases_dialog(latest, reason)
            return

        title = translate(self.language, "update_confirm_title", latest=latest)
        if install_kind == "deb":
            expected_asset = f"safebox_{latest}-1_{deb_target}_amd64.deb"
            sig_readiness, _pk, _ms = get_signature_verification_readiness()
            sig_status = translate(
                self.language, f"update_integrity_status_{sig_readiness}"
            )
            body = translate(
                self.language,
                "update_confirm_deb",
                target=deb_target,
                asset=expected_asset,
                sig_status=sig_status,
            )
        else:
            body = translate(
                self.language,
                "update_confirm_git",
                path=safe_display_text(detail, max_chars=200),
            )

        window = getattr(self, "window", None)
        if window is not None and hasattr(self, "Adw") and hasattr(self.Adw, "MessageDialog"):
            dialog = self.Adw.MessageDialog.new(window, title, body)
            dialog.add_response("cancel", translate(self.language, "cancel"))
            dialog.add_response("update", translate(self.language, "update_confirm_proceed"))
            dialog.set_response_appearance(
                "update", self.Adw.ResponseAppearance.SUGGESTED
            )
            dialog.set_default_response("update")
            dialog.set_close_response("cancel")
            dialog.connect(
                "response",
                lambda _d, resp: (
                    self._start_verified_update_async(install_kind, detail, deb_target, latest)
                    if resp == "update"
                    else None
                ),
            )
            dialog.present()
        elif window is not None and hasattr(self, "Gtk") and hasattr(self.Gtk, "MessageDialog"):
            dialog = self.Gtk.MessageDialog(
                transient_for=window,
                modal=True,
                message_type=self.Gtk.MessageType.QUESTION,
                buttons=self.Gtk.ButtonsType.NONE,
                text=title,
                secondary_text=body,
            )
            dialog.add_button(
                translate(self.language, "cancel"), self.Gtk.ResponseType.CANCEL
            )
            dialog.add_button(
                translate(self.language, "update_confirm_proceed"),
                self.Gtk.ResponseType.ACCEPT,
            )

            def _on_gtk_resp(msg_dialog, resp):
                msg_dialog.destroy()
                if resp == self.Gtk.ResponseType.ACCEPT:
                    self._start_verified_update_async(
                        install_kind, detail, deb_target, latest
                    )

            dialog.connect("response", _on_gtk_resp)
            dialog.present()

    def _present_open_releases_dialog(self, latest, reason):
        if getattr(self, "_closing", False):
            return
        window = getattr(self, "window", None)
        title = translate(self.language, "update_info_title")
        body = translate(
            self.language, "update_info_other", detail=reason, latest=latest
        )
        if window is not None and hasattr(self, "Adw") and hasattr(self.Adw, "MessageDialog"):
            dialog = self.Adw.MessageDialog.new(window, title, body)
            dialog.add_response("cancel", translate(self.language, "close"))
            dialog.add_response(
                "open", translate(self.language, "update_open_releases_btn")
            )
            dialog.set_response_appearance(
                "open", self.Adw.ResponseAppearance.SUGGESTED
            )
            dialog.set_default_response("open")
            dialog.set_close_response("cancel")
            dialog.connect(
                "response",
                lambda _d, resp: self._open_releases_page() if resp == "open" else None,
            )
            dialog.present()
        else:
            self._present_simple_message_dialog(title, body)

    def _execute_verified_deb_update(self, deb_target, expected_latest, lang):
        rel_ver, assets, fetch_err = fetch_latest_release_manifest()
        if fetch_err or not rel_ver or not isinstance(assets, dict):
            return False, translate(
                lang,
                "update_err_release_fetch",
                detail=fetch_err or translate(lang, "unknown_error"),
            )
        deb_name = f"safebox_{rel_ver}-1_{deb_target}_amd64.deb"
        sums_name = "SHA256SUMS.txt"
        sig_name = "SHA256SUMS.txt.minisig"
        sig_readiness, pubkey, _minisign_bin = get_signature_verification_readiness()
        if sig_readiness == "minisign_missing":
            return False, translate(lang, "update_err_minisign_missing")

        deb_url = assets.get(deb_name)
        if not deb_url:
            return False, translate(
                lang, "update_err_asset_missing", latest=rel_ver, name=deb_name
            )
        sums_url = assets.get(sums_name)
        if not sums_url:
            return False, translate(
                lang, "update_err_asset_missing", latest=rel_ver, name=sums_name
            )
        sig_url = assets.get(sig_name) if sig_readiness == "ready" else None
        if sig_readiness == "ready" and not sig_url:
            return False, translate(
                lang, "update_err_sig_missing", latest=rel_ver
            )

        urls_to_check = [sums_url, deb_url]
        if sig_url:
            urls_to_check.append(sig_url)
        for candidate_url in urls_to_check:
            if not is_trusted_github_release_asset_url(candidate_url):
                return False, translate(
                    lang,
                    "update_err_url_untrusted",
                    url=safe_display_text(candidate_url, max_chars=200),
                )

        pkexec_bin = shutil.which("pkexec")
        if not pkexec_bin:
            return False, translate(lang, "update_err_pkexec_missing")

        with tempfile.TemporaryDirectory(prefix="safebox-update-") as tmp_dir:
            os.chmod(tmp_dir, 0o700)
            sums_path = os.path.join(tmp_dir, sums_name)
            sig_path = os.path.join(tmp_dir, sig_name)
            deb_path = os.path.join(tmp_dir, deb_name)
            try:
                _download_bounded_url(sums_url, sums_path, _MAX_SHA256SUMS_BYTES)
            except Exception as exc:
                return False, translate(
                    lang,
                    "update_err_download",
                    name=sums_name,
                    detail=safe_display_text(exc, max_chars=240),
                )

            signature_verified = False
            if sig_readiness == "ready":
                try:
                    _download_bounded_url(sig_url, sig_path, _MAX_MINISIG_BYTES)
                except Exception as exc:
                    return False, translate(
                        lang,
                        "update_err_download",
                        name=sig_name,
                        detail=safe_display_text(exc, max_chars=240),
                    )
                sig_ok, _sig_code, sig_detail = verify_minisign_signature(
                    sums_path, sig_path, pubkey=pubkey
                )
                if not sig_ok:
                    return False, translate(
                        lang,
                        "update_err_sig_invalid",
                        detail=sig_detail or translate(lang, "unknown_error"),
                    )
                signature_verified = True
            try:
                with open(sums_path, "r", encoding="utf-8", errors="replace") as sf:
                    sums_text = sf.read(_MAX_SHA256SUMS_BYTES)
            except OSError as exc:
                return False, translate(
                    lang,
                    "update_err_download",
                    name=sums_name,
                    detail=safe_display_text(exc, max_chars=240),
                )

            expected_sha = parse_sha256sums_for_asset(sums_text, deb_name)
            if not expected_sha:
                return False, translate(
                    lang, "update_err_checksum_missing", name=deb_name
                )

            try:
                _download_bounded_url(deb_url, deb_path, _MAX_DEB_DOWNLOAD_BYTES)
            except Exception as exc:
                return False, translate(
                    lang,
                    "update_err_download",
                    name=deb_name,
                    detail=safe_display_text(exc, max_chars=240),
                )

            if not verify_file_sha256(deb_path, expected_sha):
                return False, translate(
                    lang, "update_err_checksum_mismatch", name=deb_name
                )

            try:
                os.chmod(deb_path, 0o644)
                os.chmod(tmp_dir, 0o755)
                res = subprocess.run(
                    [pkexec_bin, "apt", "install", "-y", deb_path],
                    stdin=subprocess.DEVNULL,
                    capture_output=True,
                    text=True,
                    timeout=600,
                    check=False,
                )
            except (OSError, subprocess.TimeoutExpired) as exc:
                return False, translate(
                    lang,
                    "update_err_apt_failed",
                    code=-1,
                    detail=safe_display_text(exc, max_chars=300),
                )

            if res.returncode == 0:
                ok_key = (
                    "update_result_ok_body_signed"
                    if signature_verified
                    else "update_result_ok_body_sha_only"
                )
                return True, translate(lang, ok_key)
            combined_out = safe_display_text(
                ((res.stderr or "") + "\n" + (res.stdout or "")).strip(),
                max_chars=400,
            )
            if res.returncode in (126, 127):
                if "not found" in combined_out.lower() and "pkexec" in combined_out.lower():
                    return False, translate(lang, "update_err_pkexec_missing")
                return False, translate(
                    lang, "update_err_pkexec_cancelled", code=res.returncode
                )
            lower_out = combined_out.lower()
            if any(
                marker in lower_out
                for marker in (
                    "could not get lock",
                    "unable to lock",
                    "dpkg frontend lock",
                    "kilit alınamadı",
                    "kilidi alınamadı",
                )
            ):
                return False, translate(
                    lang, "update_err_apt_lock", detail=combined_out
                )
            return False, translate(
                lang,
                "update_err_apt_failed",
                code=res.returncode,
                detail=combined_out or translate(lang, "unknown_error"),
            )

    def _execute_verified_git_update(self, repo_dir, lang):
        git_bin = shutil.which("git")
        if not git_bin:
            return False, translate(
                lang, "update_err_git_pull", detail="git binary not found"
            )
        git_env = os.environ.copy()
        git_env["GIT_TERMINAL_PROMPT"] = "0"
        git_env["GIT_SSH_COMMAND"] = "ssh -oBatchMode=yes"
        try:
            st_res = subprocess.run(
                [git_bin, "-C", repo_dir, "status", "--porcelain"],
                stdin=subprocess.DEVNULL,
                capture_output=True,
                text=True,
                timeout=15,
                check=False,
                env=git_env,
            )
        except (OSError, subprocess.TimeoutExpired) as exc:
            return False, translate(
                lang,
                "update_err_git_pull",
                detail=safe_display_text(exc, max_chars=240),
            )
        if st_res.returncode != 0:
            return False, translate(
                lang,
                "update_err_git_pull",
                detail=safe_display_text(
                    st_res.stderr or st_res.stdout, max_chars=240
                ),
            )
        if (st_res.stdout or "").strip():
            return False, translate(
                lang,
                "update_err_dirty_git",
                path=safe_display_text(repo_dir, max_chars=200),
            )

        try:
            pull_res = subprocess.run(
                [git_bin, "-C", repo_dir, "pull", "--ff-only"],
                stdin=subprocess.DEVNULL,
                capture_output=True,
                text=True,
                timeout=120,
                check=False,
                env=git_env,
            )
        except (OSError, subprocess.TimeoutExpired) as exc:
            return False, translate(
                lang,
                "update_err_git_pull",
                detail=safe_display_text(exc, max_chars=240),
            )
        if pull_res.returncode != 0:
            return False, translate(
                lang,
                "update_err_git_pull",
                detail=safe_display_text(
                    pull_res.stderr or pull_res.stdout, max_chars=300
                ),
            )

        cargo_bin = shutil.which("cargo")
        if not cargo_bin:
            candidate_cargo = os.path.expanduser("~/.cargo/bin/cargo")
            if os.path.isfile(candidate_cargo) and os.access(candidate_cargo, os.X_OK):
                cargo_bin = candidate_cargo
        if not cargo_bin:
            return False, translate(lang, "update_err_cargo_missing")

        try:
            build_res = subprocess.run(
                [cargo_bin, "build", "--release", "--workspace", "--locked"],
                cwd=repo_dir,
                stdin=subprocess.DEVNULL,
                capture_output=True,
                text=True,
                timeout=600,
                check=False,
            )
        except (OSError, subprocess.TimeoutExpired) as exc:
            return False, translate(
                lang,
                "update_err_cargo_build",
                detail=safe_display_text(exc, max_chars=300),
            )
        if build_res.returncode != 0:
            return False, translate(
                lang,
                "update_err_cargo_build",
                detail=safe_display_text(
                    build_res.stderr or build_res.stdout, max_chars=350
                ),
            )
        return True, translate(lang, "update_result_ok_body")

    def _start_verified_update_async(
        self, install_kind, detail, deb_target, expected_latest
    ):
        if getattr(self, "_closing", False) or getattr(
            self, "_update_install_in_progress", False
        ):
            return
        self._update_install_in_progress = True
        self._sync_update_status_widgets()
        lang = self.language

        def worker():
            ok = False
            msg = ""
            try:
                if install_kind == "deb":
                    ok, msg = self._execute_verified_deb_update(
                        deb_target, expected_latest, lang
                    )
                elif install_kind == "git":
                    ok, msg = self._execute_verified_git_update(detail, lang)
                else:
                    ok = False
                    msg = translate(
                        lang,
                        "update_info_other",
                        detail=safe_display_text(detail, max_chars=120),
                        latest=expected_latest,
                    )
            except Exception as exc:
                ok = False
                msg = safe_display_text(exc, max_chars=300)
            if hasattr(self, "GLib") and hasattr(self.GLib, "idle_add"):
                self.GLib.idle_add(
                    self._finish_verified_update, ok, msg, expected_latest
                )

        threading.Thread(target=worker, daemon=True).start()

    def _finish_verified_update(self, success, message, target_version=None):
        self._update_install_in_progress = False
        if getattr(self, "_closing", False):
            return False
        if success:
            if target_version:
                self.version = target_version
                self._latest_version = target_version
            self._update_status = "up_to_date"
            self._sync_update_status_widgets()
            self.append_log(f"[OK] {message}")
            self._present_simple_message_dialog(
                translate(self.language, "update_result_ok_title"),
                message,
                is_error=False,
            )
        else:
            self._sync_update_status_widgets()
            prefix = "[HATA]" if self.language == "tr" else "[ERROR]"
            self.append_log(f"{prefix} {message}", is_error=True)
            self._present_simple_message_dialog(
                translate(self.language, "update_result_err_title"),
                message,
                is_error=True,
            )
        return False

    def _on_window_close_request(self, *_args):
        self._closing = True
        self._cancel_status_poll()
        self._cancel_update_checks()
        self._stop_clipboard_bridge()
        queue = getattr(self, "_transfer_queue", None)
        if queue is not None:
            queue.close()
        return False

    def _schedule_status_poll(self, interval_secs=None):
        if getattr(self, "_closing", False):
            return
        if not hasattr(self, "GLib") or not hasattr(self.GLib, "timeout_add_seconds"):
            return
        target = interval_secs or poll_interval_seconds(
            getattr(self, "_status_data", None), busy=self._is_busy()
        )
        if (
            getattr(self, "_poll_source_id", None) is not None
            and getattr(self, "_poll_interval_secs", None) == target
        ):
            return
        self._cancel_status_poll()
        self._poll_interval_secs = target
        self._poll_source_id = self.GLib.timeout_add_seconds(target, self._poll_status)

    def refresh_status(self):
        if getattr(self, "_closing", False):
            return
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
        if getattr(self, "_closing", False):
            return False
        self._status_data = status or {}
        self._status_diagnostic = diagnostic
        self._advance_watchdog_state(self._status_data)
        self._sync_clipboard_bridge(self._status_data)
        self._update_status_labels()
        self._update_resource_monitor(self._status_data)
        if (
            isinstance(status, dict)
            and status.get("running") is False
            and diagnostic is None
            and not self._is_busy()
        ):
            self._last_idle_fingerprint = self._current_idle_fingerprint()
        else:
            self._last_idle_fingerprint = None
        self._schedule_status_poll()
        return False

    def _poll_status(self):
        if getattr(self, "_closing", False):
            self._poll_source_id = None
            self._poll_interval_secs = None
            return False
        if getattr(self, "_status_refresh_pending", False):
            return True
        busy = self._is_busy()
        status = getattr(self, "_status_data", None)
        if not busy and isinstance(status, dict) and status.get("running") is False:
            current_fp = self._current_idle_fingerprint()
            if should_skip_idle_poll(
                status,
                busy=busy,
                diagnostic=getattr(self, "_status_diagnostic", None),
                previous_fingerprint=getattr(self, "_last_idle_fingerprint", None),
                current_fingerprint=current_fp,
            ):
                self._schedule_status_poll(IDLE_POLL_INTERVAL_SECONDS)
                return True
        self.refresh_status()
        return True

    def _copy_log(self, button):
        buf = self.console_view.get_buffer()
        start, end = buf.get_bounds()
        self.Gdk.Display.get_default().get_clipboard().set(
            buf.get_text(start, end, True)
        )
        self.append_log(translate(self.language, "copied"))

    def _clear_log(self, button):
        self.console_view.get_buffer().set_text("")
        self.append_log(translate(self.language, "log_cleared"))

    def _refresh_diagnostics(self, button):
        self.refresh_status()
        if getattr(self, "_busy_diagnostics", False):
            return
        self._busy_diagnostics = True
        if hasattr(self, "refresh_button"):
            self.refresh_button.set_sensitive(False)
        lang = self.language
        gui_version = self.version
        status_snapshot = dict(getattr(self, "_status_data", {}) or {})

        def scan_thread():
            fresh_status = None
            fresh_diag = None
            try:
                fresh_status, fresh_diag = self._query_core_status_with_diagnostic()
            except Exception:
                fresh_status = None
            effective_status = (
                fresh_status if isinstance(fresh_status, dict) else status_snapshot
            )
            try:
                lines, _ok, _warn, _err, _fix = collect_health_diagnostics(
                    gui_version=gui_version,
                    language=lang,
                    status_data=effective_status,
                )
            except Exception as exc:
                prefix = "[HATA]" if lang == "tr" else "[ERROR]"
                lines = [(f"{prefix} {safe_display_text(exc)}", True)]

            def emit_results():
                self._busy_diagnostics = False
                if getattr(self, "_closing", False):
                    return False
                if isinstance(fresh_status, dict):
                    self._finish_status_refresh(fresh_status, fresh_diag)
                if hasattr(self, "refresh_button"):
                    self.refresh_button.set_sensitive(True)
                for line_text, is_err in lines:
                    self.append_log(line_text, is_error=is_err)
                return False

            if hasattr(self, "GLib") and hasattr(self.GLib, "idle_add"):
                self.GLib.idle_add(emit_results)
            else:
                emit_results()

        threading.Thread(target=scan_thread, daemon=True).start()

    def append_log(self, text, is_error=False):
        if getattr(self, "_closing", False) or not hasattr(self, "console_view"):
            return False
        buf = self.console_view.get_buffer()
        line = _ANSI_RE.sub("", str(text))
        start_offset = buf.get_char_count()
        buf.insert(buf.get_end_iter(), line + "\n")
        stripped = line.lstrip()
        if is_error_log_line(line, is_error):
            buf.apply_tag(
                self.error_tag,
                buf.get_iter_at_offset(start_offset),
                buf.get_end_iter(),
            )
        elif hasattr(self, "warn_tag") and stripped.startswith(
            ("[UYARI]", "[WARN]", "[WARNING]")
        ):
            buf.apply_tag(
                self.warn_tag,
                buf.get_iter_at_offset(start_offset),
                buf.get_end_iter(),
            )
        elif hasattr(self, "info_tag") and stripped.startswith(
            ("[BİLGİ]", "[INFO]")
        ):
            buf.apply_tag(
                self.info_tag,
                buf.get_iter_at_offset(start_offset),
                buf.get_end_iter(),
            )
        elif hasattr(self, "ok_tag") and stripped.startswith("[OK]"):
            buf.apply_tag(
                self.ok_tag,
                buf.get_iter_at_offset(start_offset),
                buf.get_end_iter(),
            )
        end_iter = buf.get_end_iter()
        if getattr(self, "_end_mark", None) is None or buf.get_mark("end") is None:
            self._end_mark = buf.create_mark("end", end_iter, False)
        else:
            buf.move_mark(self._end_mark, end_iter)
        self.console_view.scroll_to_mark(self._end_mark, 0.05, True, 0.0, 1.0)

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
        status, _diagnostic = self._query_core_status_with_diagnostic()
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

    def _fit_sandbox_resolution(self, requested):
        if hasattr(self, "Gdk"):
            self.screen_workarea = self._host_screen_workarea()
        return fit_resolution_to_workarea(requested, *self.screen_workarea)

    def _host_screen_workarea(self):
        monitor_size = None
        try:
            display = self.Gdk.Display.get_default()
            monitors = display.get_monitors() if display is not None else None
            if monitors is not None and monitors.get_n_items():
                geometry = monitors.get_item(0).get_geometry()
                monitor_size = (geometry.width, geometry.height)
        except (AttributeError, RuntimeError):
            pass
        self.screen_monitor_size = monitor_size

        workarea = None
        try:
            result = subprocess.run(
                ["xprop", "-root", "_NET_WORKAREA"],
                capture_output=True,
                text=True,
                timeout=1,
            )
            match = re.search(
                r"=\s*-?\d+,\s*-?\d+,\s*(\d+),\s*(\d+)",
                result.stdout,
            )
            if result.returncode == 0 and match:
                workarea = (int(match.group(1)), int(match.group(2)))
        except (OSError, subprocess.TimeoutExpired):
            pass

        if monitor_size and workarea:
            return (min(monitor_size[0], workarea[0]), min(monitor_size[1], workarea[1]))
        if workarea:
            return workarea
        if monitor_size:
            return (max(800, monitor_size[0] - 32), max(540, monitor_size[1] - 116))
        return (
            max(int(resolution.split("x", 1)[0]) for resolution in RESOLUTIONS),
            max(int(resolution.split("x", 1)[1]) for resolution in RESOLUTIONS),
        )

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
            self.append_log(translate(self.language, "console_help_text", version=self.version))
        elif cmd == "clear":
            self.console_view.get_buffer().set_text("")
        elif cmd == "developer":
            self.dev_mode = not self.dev_mode
            st = translate(self.language, "state_on" if self.dev_mode else "state_off")
            self.append_log(translate(self.language, "developer_mode_state", state=st))
            if self.dev_mode:
                self.append_log(translate(self.language, "developer_cmds_hint"))
        elif cmd in ("status", "sysinfo", "purge"):
            lang = self.language
            selected_mode = SANDBOX_MODES[self.sandbox_mode_combo.get_selected()]
            selected_desktop = translate(
                lang,
                f"desktop_{DESKTOP_ENVIRONMENTS[self.desktop_environment_combo.get_selected()]}",
            )

            def run_console_builtin():
                if cmd == "status":
                    status_data = {}
                    pid = self._find_running_sandbox_pid(retries=1, status_out=status_data)
                    active_desktop = (status_data.get("desktop") if status_data else None) or selected_desktop
                    if pid:
                        extra = ""
                        if status_data.get("running"):
                            disp = status_data.get("display") or "?"
                            if status_data.get("ram_mb"):
                                ram = f"{status_data['ram_mb']}MB"
                            elif status_data.get("ram_gb"):
                                ram = f"{status_data['ram_gb']}GB"
                            else:
                                ram = "?"
                            cpu = status_data.get("cpu_cores") or "?"
                            seccomp_st = translate(
                                lang,
                                "console_seccomp_enabled"
                                if status_data.get("seccomp")
                                else "console_seccomp_disabled",
                            )
                            net_st = translate(
                                lang,
                                "console_net_shared"
                                if status_data.get("net")
                                else "console_net_isolated",
                            )
                            extra = translate(
                                lang,
                                "console_status_running_details",
                                display=disp,
                                ram=ram,
                                cpu=cpu,
                                net=net_st,
                                seccomp=seccomp_st,
                            )
                        msg = (
                            translate(
                                lang,
                                "console_status_running",
                                pid=pid,
                                desktop=active_desktop,
                            )
                            + extra,
                            False,
                        )
                    else:
                        msg = (
                            translate(
                                lang,
                                "console_status_idle",
                                desktop=selected_desktop,
                            ),
                            False,
                        )
                elif cmd == "sysinfo":
                    status_data = self.query_core_status()
                    active_mode = (
                        status_data.get("mode")
                        if isinstance(status_data, dict) and status_data.get("mode")
                        else selected_mode
                    )
                    active_desktop = (
                        status_data.get("desktop")
                        if isinstance(status_data, dict)
                        and status_data.get("running")
                        and status_data.get("desktop")
                        else selected_desktop
                    )
                    rootfs_state = translate(
                        lang,
                        "console_rootfs_ready"
                        if (status_data and status_data.get("rootfs_ok"))
                        else "console_rootfs_missing",
                    )
                    msg = (
                        translate(
                            lang,
                            "console_sysinfo",
                            version=self.version,
                            mode=active_mode,
                            desktop=active_desktop,
                            rootfs=rootfs_state,
                        ),
                        False,
                    )
                else:
                    if self._find_running_sandbox_pid(retries=1):
                        msg = (
                            translate(lang, "console_purge_active"),
                            False,
                        )
                    else:
                        try:
                            count = _purge_safebox_cache(
                                os.path.expanduser("~/.local/share/safebox")
                            )
                            msg = (
                                translate(lang, "console_purge_done", count=count),
                                False,
                            )
                        except Exception as e:
                            msg = (translate(lang, "console_purge_failed", error=e), True)
                self.GLib.idle_add(self.append_log, msg[0], msg[1])

            threading.Thread(target=run_console_builtin, daemon=True).start()
        elif cmd in ("test", "test ultra"):
            if not self.dev_mode:
                self.append_log(translate(self.language, "developer_mode_required"))
                return

            is_ultra = (cmd == "test ultra")
            ram_mb_val = int(self.ram_stepper.get_value())
            cpu_text = str(int(self.cpu_combo.get_value()))
            expected_ram_gb = max(1, (ram_mb_val + 1023) // 1024)
            expected_cpu_cores = int(cpu_text.split()[0])
            net_shared = self.chk_net.get_active()
            seccomp_enabled = self.chk_seccomp.get_active()
            sandbox_mode = SANDBOX_MODES[self.sandbox_mode_combo.get_selected()]

            self.cmd_entry.set_sensitive(False)
            self.btn_run.set_sensitive(False)
            self.append_log(translate(self.language, "diagnostics_starting"))

            threading.Thread(
                target=self._run_diagnostics_thread,
                args=(
                    is_ultra,
                    expected_ram_gb,
                    expected_cpu_cores,
                    net_shared,
                    seccomp_enabled,
                    sandbox_mode,
                    self.language,
                    ram_mb_val,
                ),
                daemon=True,
            ).start()
        else:
            if self.dev_mode:
                try:
                    cmd_parts = shlex.split(raw_cmd)
                except ValueError as e:
                    self.append_log(
                        translate(self.language, "console_syntax_error", error=e),
                        is_error=True,
                    )
                    return

                base_cmd = cmd_parts[0] if cmd_parts else ""
                if base_cmd not in ALLOWED_DEV_CMDS:
                    self.append_log(
                        translate(self.language, "console_cmd_denied", cmd=base_cmd),
                        is_error=True,
                    )
                    self.append_log(
                        translate(
                            self.language,
                            "console_cmd_allowed",
                            allowed=", ".join(sorted(ALLOWED_DEV_CMDS)),
                        )
                    )
                    return

                lang = self.language

                def run_dev_cmd():
                    try:
                        res = subprocess.run(cmd_parts, capture_output=True, text=True, timeout=5)
                        if res.stdout:
                            self.GLib.idle_add(self.append_log, res.stdout.strip(), False)
                        if res.stderr:
                            self.GLib.idle_add(self.append_log, f"[STDERR] {res.stderr.strip()}", True)
                        if res.returncode != 0:
                            self.GLib.idle_add(
                                self.append_log,
                                translate(lang, "console_exit_warning", code=res.returncode),
                                False,
                            )
                    except Exception as e:
                        prefix = "[HATA]" if lang == "tr" else "[ERROR]"
                        self.GLib.idle_add(self.append_log, f"{prefix} {e}", True)

                threading.Thread(target=run_dev_cmd, daemon=True).start()
            else:
                self.append_log(translate(self.language, "console_invalid_command"))

    def _run_diagnostics_thread(
        self,
        is_ultra,
        expected_ram_gb,
        expected_cpu_cores,
        net_shared,
        seccomp_enabled=True,
        sandbox_mode="host",
        language=None,
        expected_ram_mb=None,
    ):
        def log(msg):
            if not getattr(self, "_closing", False):
                self.GLib.idle_add(self.append_log, msg)

        def reenable_console():
            if getattr(self, "_closing", False):
                return False
            self.cmd_entry.set_sensitive(True)
            self.btn_run.set_sensitive(True)
            return False

        run_diagnostics(
            is_ultra=is_ultra,
            expected_ram_gb=expected_ram_gb,
            expected_cpu_cores=expected_cpu_cores,
            net_shared=net_shared,
            seccomp_enabled=seccomp_enabled,
            sandbox_mode=sandbox_mode,
            language=language or self.language,
            query_status_fn=self.query_core_status,
            find_pid_fn=self._find_running_sandbox_pid,
            log_fn=log,
            on_complete_fn=lambda: self.GLib.idle_add(reenable_console),
            cpu_count_fn=_allowed_cpu_count,
            parse_cpu_list_fn=_cpu_list_count,
            expected_ram_mb=expected_ram_mb,
        )

    def _show_profile_required_dialog(self):
        title = translate(self.language, "profile_required_title")
        body = translate(self.language, "profile_required_body")
        if hasattr(self, "Adw") and hasattr(self.Adw, "MessageDialog"):
            dialog = self.Adw.MessageDialog.new(self.window, title, body)
            dialog.add_response("close", translate(self.language, "close"))
            dialog.set_default_response("close")
            dialog.set_close_response("close")
            dialog.present()
            return
        if hasattr(self, "Gtk") and hasattr(self.Gtk, "MessageDialog"):
            dialog = self.Gtk.MessageDialog(
                transient_for=getattr(self, "window", None),
                modal=True,
                message_type=self.Gtk.MessageType.WARNING,
                buttons=self.Gtk.ButtonsType.CLOSE,
                text=title,
                secondary_text=body,
            )
            dialog.connect("response", lambda d, _r: d.destroy())
            dialog.present()

    def on_start_sandbox(self, widget, import_file=None):
        if self._busy_starting or self._busy_installing or self._busy_stopping:
            return
        if getattr(self, "selected_profile", None) is None:
            self.append_log(
                translate(self.language, "profile_required_log"), is_error=True
            )
            self._show_profile_required_dialog()
            return
        queue = getattr(self, "_transfer_queue", None)
        if import_file is None:
            if queue is not None and queue.is_busy():
                self.append_log(
                    translate(self.language, "import_queue_busy_error"), is_error=True
                )
                return
            import_files = queue.ready_staged_paths() if queue is not None else []
        elif isinstance(import_file, (list, tuple)):
            import_files = [p for p in import_file if isinstance(p, str) and p]
        else:
            import_files = [import_file]
        ram_mb = int(self.ram_stepper.get_value())
        ram_gb_val = max(1, (ram_mb + 1023) // 1024)
        cpu_text = str(int(self.cpu_combo.get_value()))
        requested_res = self._combo_value(self.res_combo)
        start_fullscreen = (
            hasattr(self, "chk_start_fullscreen")
            and self.chk_start_fullscreen.get_active()
        )
        res = self._fit_sandbox_resolution(requested_res)
        if ram_mb <= 0 or not cpu_text or not res:
            self.append_log(translate(self.language, "start_select_resources"), is_error=True)
            return
        if not start_fullscreen and res != requested_res:
            self.append_log(
                translate(
                    self.language,
                    "resolution_adjusted",
                    requested=requested_res,
                    actual=res,
                )
            )

        ram = str(ram_gb_val)
        cpu = cpu_text.split()[0]
        net = "1" if self.chk_net.get_active() else "0"
        audio = "1" if self.chk_audio.get_active() else "0"
        share = "1" if self.chk_share.get_active() else "0"
        seccomp = "1" if self.chk_seccomp.get_active() else "0"
        sandbox_mode = SANDBOX_MODES[self.sandbox_mode_combo.get_selected()]
        desktop_environment = DESKTOP_ENVIRONMENTS[
            self.desktop_environment_combo.get_selected()
        ]
        experimental_writable = (
            sandbox_mode == "rootfs"
            and hasattr(self, "chk_experimental_writable")
            and self.chk_experimental_writable.get_active()
        )
        experimental_sudo = (
            sandbox_mode == "rootfs"
            and hasattr(self, "chk_experimental_sudo")
            and self.chk_experimental_sudo.get_active()
        )
        pids_max = self._current_pids_max()
        disable_swap = self._current_disable_swap()
        strict_seccomp = self._current_strict_seccomp()
        identity_mask = self._current_identity_mask()
        quarantine_export = self._current_quarantine_export()
        landlock = self._current_landlock()
        non_dumpable = self._current_non_dumpable()

        self.btn_import_file.set_sensitive(False)
        self._launch_id = getattr(self, "_launch_id", 0) + 1
        launch_id = self._launch_id
        if not hasattr(self, "_session_captures"):
            self._session_captures = {}
        self._stop_requested = False
        self._busy_starting = True
        self._busy_importing = bool(import_files)
        self._clipboard_missing_warned = False
        self._last_idle_fingerprint = None
        if getattr(self, "session_report_enabled", False):
            q_counts = queue.counts() if queue is not None else {}
            self._session_report_tracker = SessionSecurityReportTracker(
                safebox_version=self.version,
                security_profile=getattr(self, "active_profile_name", None)
                or getattr(self, "selected_profile", None)
                or "none",
                sandbox_mode=sandbox_mode,
                configured_ram_mb=ram_mb,
                configured_cpu_cores=int(cpu),
                mechanisms={
                    "seccomp": seccomp == "1",
                    "strict_seccomp": strict_seccomp,
                    "landlock": landlock,
                    "non_dumpable": non_dumpable,
                    "disable_swap": disable_swap,
                    "identity_mask": identity_mask,
                    "quarantine_export": quarantine_export,
                    "pids_max": pids_max,
                },
                open_permissions={
                    "network": net == "1",
                    "audio": audio == "1",
                    "shared_folder": share == "1",
                    "clipboard_mode": self._current_clipboard_mode(),
                    "experimental_writable_rootfs": experimental_writable,
                    "experimental_sudo": experimental_sudo,
                },
                imported_count=len(import_files),
                import_rejected_count=int(q_counts.get("rejected", 0))
                + int(q_counts.get("error", 0)),
            )
        else:
            self._session_report_tracker = None
        self._update_status_labels()
        self._schedule_status_poll(ACTIVE_POLL_INTERVAL_SECONDS)
        if self._current_clipboard_mode() != "off":
            tool_name, _tool_path = detect_clipboard_tool()
            if not tool_name:
                self._clipboard_missing_warned = True
                self.append_log(
                    translate(self.language, "clipboard_tool_missing"),
                    is_error=True,
                )
        self.append_log(
            translate(
                self.language,
                "start_launching_log",
                mode=sandbox_mode,
                desktop=desktop_environment,
                ram=f"{ram_mb}MB",
                cpu=cpu,
                res=res,
                seccomp=seccomp,
            )
        )

        lang = self.language

        def run_thread():
            engine_path = resolve_bin("safebox-core")
            cmd = [
                engine_path,
                "--mode",
                sandbox_mode,
                "--desktop",
                desktop_environment,
                "--ram-mb",
                str(ram_mb),
            ]
            if start_fullscreen:
                cmd.append("--fullscreen")
            if experimental_writable:
                cmd.append("--experimental-writable")
            if experimental_sudo:
                cmd.append("--experimental-sudo")
            if pids_max != DEFAULT_PIDS_MAX:
                cmd.extend(["--pids-max", str(pids_max)])
            if not disable_swap:
                cmd.append("--allow-swap")
            if strict_seccomp:
                cmd.append("--strict-seccomp")
            if identity_mask:
                cmd.append("--identity-mask")
            if quarantine_export:
                cmd.append("--quarantine-export")
            if landlock:
                cmd.append("--landlock")
            if non_dumpable:
                cmd.append("--non-dumpable")
            cmd.extend(
                [
                    ram,
                    cpu,
                    res,
                    share,
                    audio,
                    net,
                    seccomp,
                ]
            )
            for staged_path in import_files:
                cmd.extend(["--import-file", staged_path])

            session_lines = collections.deque(maxlen=200)
            lines_lock = threading.Lock()
            launch_err = None

            def forward_output(stream, is_error):
                if stream is None:
                    return
                for line in stream:
                    cleaned = line.rstrip("\r\n")
                    with lines_lock:
                        session_lines.append(cleaned)
                    if not getattr(self, "_closing", False):
                        self.GLib.idle_add(self.append_log, cleaned, is_error)

            rc = 1
            try:
                if (
                    getattr(self, "_closing", False)
                    or getattr(self, "_stop_requested", False)
                    or getattr(self, "_launch_id", launch_id) != launch_id
                ):
                    rc = 143
                else:
                    launch_env = os.environ.copy()
                    host_tz = host_timezone_name()
                    if host_tz:
                        launch_env["TZ"] = host_tz
                    if not launch_env.get("SAFEBOX_LANG"):
                        if lang == "tr":
                            launch_env["SAFEBOX_LANG"] = "tr_TR.UTF-8"
                        elif lang == "en":
                            launch_env["SAFEBOX_LANG"] = "en_US.UTF-8"
                    proc = subprocess.Popen(
                        cmd,
                        stdout=subprocess.PIPE,
                        stderr=subprocess.PIPE,
                        text=True,
                        encoding="utf-8",
                        errors="replace",
                        bufsize=1,
                        env=launch_env,
                    )
                    lock = getattr(self, "_proc_lock", None)
                    cancelled = False
                    if lock is not None:
                        with lock:
                            if (
                                getattr(self, "_closing", False)
                                or getattr(self, "_stop_requested", False)
                                or getattr(self, "_launch_id", launch_id) != launch_id
                            ):
                                cancelled = True
                            else:
                                self._sandbox_proc = proc
                    else:
                        if (
                            getattr(self, "_closing", False)
                            or getattr(self, "_stop_requested", False)
                            or getattr(self, "_launch_id", launch_id) != launch_id
                        ):
                            cancelled = True
                        else:
                            self._sandbox_proc = proc
                    if cancelled:
                        try:
                            proc.terminate()
                        except OSError:
                            pass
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
            except Exception as error:
                launch_err = str(error)
                if not getattr(self, "_closing", False):
                    self.GLib.idle_add(
                        self.append_log,
                        translate(lang, "engine_launch_failed", error=error),
                        True,
                    )
                rc = 1
            finally:
                with lines_lock:
                    captured_snapshot = list(session_lines)
                self._session_captures[launch_id] = {
                    "lines": captured_snapshot,
                    "error": launch_err,
                }

                def _deliver_finish():
                    if getattr(self, "_closing", False):
                        self._session_captures.pop(launch_id, None)
                        return False
                    if getattr(self, "_launch_id", launch_id) != launch_id:
                        self._session_captures.pop(launch_id, None)
                        return False
                    self._active_finish_capture = self._session_captures.pop(
                        launch_id, None
                    )
                    try:
                        self.on_sandbox_finished(rc)
                    finally:
                        self._active_finish_capture = None
                    return False

                self.GLib.idle_add(_deliver_finish)

        threading.Thread(target=run_thread, daemon=True).start()

    def on_sandbox_finished(self, returncode, launch_id=None):
        if getattr(self, "_closing", False):
            return False
        current_launch_id = getattr(self, "_launch_id", None)
        if (
            launch_id is not None
            and current_launch_id is not None
            and launch_id != current_launch_id
        ):
            return False
        self._sandbox_proc = None
        self._stop_clipboard_bridge(
            log_stop=getattr(self, "_clipboard_bridge", None) is not None
        )
        stop_requested = bool(getattr(self, "_stop_requested", False))
        self._stop_requested = False
        capture = getattr(self, "_active_finish_capture", None)

        def _session_log_lines():
            if isinstance(capture, dict):
                lines = list(capture.get("lines") or [])
                err_msg = capture.get("error")
                if err_msg and not lines:
                    lines = [f"[ERROR] {safe_display_text(err_msg)}"]
                return lines, None
            log_path = os.path.expanduser("~/.local/share/safebox/safebox-engine.log")
            return read_recent_engine_log(log_path)

        def _finalize_session_report(shutdown_status):
            tracker = getattr(self, "_session_report_tracker", None)
            self._session_report_tracker = None
            if tracker is None or not getattr(self, "session_report_enabled", False):
                return
            lines, _err = _session_log_lines()
            q_exp, q_rej = parse_quarantine_summary_counts(lines)
            self._last_session_report = tracker.finalize(
                shutdown_status=shutdown_status,
                exit_code=returncode,
                quarantine_exported_count=q_exp,
                quarantine_rejected_count=q_rej,
            )
            self._refresh_session_report_ui()

        if stop_requested and returncode in (0, 143, -15, 130):
            _finalize_session_report("stopped_by_user")
            self._busy_starting = False
            self._busy_importing = False
            self._busy_stopping = False
            self.btn_start.set_sensitive(True)
            self.btn_start.set_label(translate(self.language, "start"))
            self._update_status_labels()
            self.append_log(translate(self.language, "sandbox_stopped_by_user_log"))
            self.refresh_status()
            return False
        if returncode == 0:
            _finalize_session_report("normal")
            self._busy_starting = False
            self._busy_importing = False
            self._busy_stopping = False
            self.btn_start.set_sensitive(True)
            self.btn_start.set_label(translate(self.language, "start"))
            self.append_log(translate(self.language, "sandbox_closed_log"))
            self.refresh_status()
            return False

        if returncode == 106:
            _finalize_session_report("already_running")
            self._busy_starting = False
            self._busy_importing = False
            self._busy_stopping = False
            self.btn_start.set_sensitive(True)
            self.btn_start.set_label(translate(self.language, "start"))
            self.append_log(translate(self.language, "sandbox_already_running_log"))
            self.refresh_status()
            return False

        if returncode == 105:
            _finalize_session_report("rootfs_missing")
            self._busy_starting = False
            self._busy_importing = False
            self._busy_stopping = False
            if not has_bundled_rootfs_squashfs():
                self._update_status_labels()
                self.append_log(
                    translate(self.language, "sandbox_rootfs_missing_log"),
                    is_error=True,
                )
                self._show_rootfs_dialog()
                return False
            self.btn_start.set_sensitive(True)
            self.btn_start.set_label(translate(self.language, "start"))
            self.refresh_status()
            recent_lines, log_read_error = _session_log_lines()
            if log_read_error:
                self.append_log(
                    translate(
                        self.language,
                        "sandbox_error_dialog_log_read_failed",
                        error=log_read_error,
                    ),
                    is_error=True,
                )
            self.append_log(
                translate(self.language, "sandbox_squashfs_mount_failed_log"),
                is_error=True,
            )
            error_lines = [
                safe_display_text(line)
                for line in recent_lines
                if any(
                    marker in line.lower()
                    for marker in (
                        "squashfs",
                        "squashfuse",
                        "unsquashfs",
                        "/dev/fuse",
                        "[hata]",
                        "[error]",
                    )
                )
            ]
            if error_lines:
                self.append_log(translate(self.language, "sandbox_error_details_header"))
                for el in error_lines[-3:]:
                    self.append_log(el, is_error=True)
                self.append_log("-------------------")
            elif log_read_error:
                error_lines = [log_read_error]
            self._show_sandbox_error_dialog(returncode, error_lines)
            return False

        _finalize_session_report("unexpected_exit")
        self.btn_start.set_sensitive(True)
        self._busy_starting = False
        self._busy_importing = False
        self.btn_start.set_label(translate(self.language, "start"))
        self.refresh_status()
        # Öncelikle ilgili alt sürecin yakalanan çıktılarını kullan; eski oturum satırlarını karıştırma.
        recent_lines, log_read_error = _session_log_lines()
        if log_read_error:
            self.append_log(
                translate(
                    self.language,
                    "sandbox_error_dialog_log_read_failed",
                    error=log_read_error,
                ),
                is_error=True,
            )

        if returncode == 107:
            if is_non_cgroup_exit_107(recent_lines):
                self.append_log(
                    translate(self.language, "sandbox_unexpected_exit_log", code=returncode),
                    is_error=True,
                )
            else:
                self.append_log(
                    translate(self.language, "sandbox_cgroup_failed_log"),
                    is_error=True,
                )
        else:
            self.append_log(
                translate(self.language, "sandbox_unexpected_exit_log", code=returncode),
                is_error=True,
            )

        error_lines = []
        if recent_lines:
            error_lines = [
                safe_display_text(line)
                for line in recent_lines
                if any(
                    marker in line.lower()
                    for marker in (
                        "bwrap:",
                        "failed to exec",
                        "[hata]",
                        "[error]",
                        "segfault",
                        "cannot",
                    )
                )
            ]
            if error_lines:
                self.append_log(translate(self.language, "sandbox_error_details_header"))
                for el in error_lines[-3:]:
                    self.append_log(el, is_error=True)
                self.append_log("-------------------")
        elif isinstance(capture, dict) and capture.get("error"):
            error_lines = [safe_display_text(capture["error"])]
        elif log_read_error:
            error_lines = [log_read_error]

        self._show_sandbox_error_dialog(returncode, error_lines)
        return False

    def _show_rootfs_dialog(self):
        title = translate(self.language, "rootfs_dialog_title")
        body = translate(self.language, "rootfs_dialog_body")
        if hasattr(self.Adw, "MessageDialog"):
            dialog = self.Adw.MessageDialog.new(self.window, title, body)
            dialog.add_response("cancel", translate(self.language, "cancel"))
            dialog.add_response("setup", translate(self.language, "install"))
            dialog.set_response_appearance(
                "setup", self.Adw.ResponseAppearance.SUGGESTED
            )
            dialog.set_default_response("setup")
            dialog.set_close_response("cancel")
            dialog.connect("response", self._on_rootfs_dialog_response)
        elif hasattr(self.Gtk, "MessageDialog"):
            dialog = self.Gtk.MessageDialog(
                transient_for=self.window,
                modal=True,
                message_type=self.Gtk.MessageType.ERROR,
                buttons=self.Gtk.ButtonsType.NONE,
                text=title,
                secondary_text=body,
            )
            dialog.add_button(
                translate(self.language, "cancel"), self.Gtk.ResponseType.CANCEL
            )
            dialog.add_button(
                translate(self.language, "install"), self.Gtk.ResponseType.ACCEPT
            )

            def on_response(message_dialog, response):
                message_dialog.destroy()
                choice = "setup" if response == self.Gtk.ResponseType.ACCEPT else "cancel"
                self._on_rootfs_dialog_response(message_dialog, choice)

            dialog.connect("response", on_response)
        else:
            self.append_log(safe_display_text(body), is_error=True)
            return
        dialog.present()

    def _show_sandbox_error_dialog(self, returncode, error_lines):
        window = getattr(self, "window", None)
        if window is None:
            return
        detail = (
            "\n".join(safe_display_text(line) for line in error_lines[-3:])
            if error_lines
            else translate(self.language, "sandbox_error_dialog_no_detail")
        )
        detail = safe_display_text(detail, max_chars=1600)
        title = translate(self.language, "sandbox_error_dialog_title")
        body = translate(
            self.language,
            "sandbox_error_dialog_body",
            code=returncode,
            detail=detail,
        )
        if hasattr(self.Adw, "MessageDialog"):
            dialog = self.Adw.MessageDialog.new(window, title, body)
            dialog.add_response("close", translate(self.language, "close"))
            dialog.set_default_response("close")
            dialog.set_close_response("close")
            dialog.present()
        elif hasattr(self.Gtk, "MessageDialog"):
            dialog = self.Gtk.MessageDialog(
                transient_for=window,
                modal=True,
                message_type=self.Gtk.MessageType.ERROR,
                buttons=self.Gtk.ButtonsType.CLOSE,
                text=title,
                secondary_text=body,
            )
            dialog.connect("response", lambda d, *_args: d.destroy())
            dialog.present()
        else:
            self.append_log(safe_display_text(body, max_chars=1600), is_error=True)

    def _on_rootfs_dialog_response(self, dialog, response):
        if response != "setup":
            self._busy_starting = False
            self._busy_importing = False
            self.refresh_status()
            return
        self._busy_starting = False
        self._busy_importing = False
        self._start_rootfs_install()

    def _start_rootfs_install(self, *_args):
        if self._busy_installing or self._busy_starting or self._busy_stopping:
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
        setup_bin = resolve_bin("safebox-setup")
        if not os.path.isfile(setup_bin) or not os.access(setup_bin, os.X_OK):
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
        self._last_idle_fingerprint = None
        self._update_status_labels()
        self._schedule_status_poll(ACTIVE_POLL_INTERVAL_SECONDS)
        self.append_log(translate(self.language, "rootfs_install_started"))
        self.nav_list.select_row(self.nav_rows[3])
        lang = self.language

        def setup_thread():
            returncode = 127
            try:
                process = subprocess.Popen(
                    ["pkexec", setup_bin, "--yes"],
                    stdout=subprocess.PIPE,
                    stderr=subprocess.STDOUT,
                    text=True,
                    encoding="utf-8",
                    errors="replace",
                    bufsize=1,
                )
                if process.stdout is not None:
                    for line in process.stdout:
                        if not getattr(self, "_closing", False):
                            self.GLib.idle_add(
                                self.append_log, line.rstrip("\r\n")
                            )
                returncode = process.wait()
            except Exception as error:
                if not getattr(self, "_closing", False):
                    self.GLib.idle_add(
                        self.append_log,
                        translate(
                            lang,
                            "rootfs_install_unavailable",
                            code=127,
                            error=str(error),
                        ),
                        True,
                    )
                returncode = 127
            finally:
                self.GLib.idle_add(self._finish_rootfs_install, returncode)

        threading.Thread(target=setup_thread, daemon=True).start()

    def _finish_rootfs_install(self, returncode):
        if getattr(self, "_closing", False):
            return False
        self._busy_installing = False
        key = "rootfs_install_success" if returncode == 0 else "rootfs_install_failure"
        self.append_log(
            translate(self.language, key, code=returncode),
            is_error=returncode != 0,
        )
        self.refresh_status()
        return False


def main():
    global _GTK, GLib
    import sys

    os.environ.setdefault("NO_AT_BRIDGE", "1")
    os.environ.setdefault("GSK_RENDERER", "cairo")
    import gi

    gi.require_version("Gtk", "4.0")
    gi.require_version("Adw", "1")
    gi.require_version("Gdk", "4.0")
    gi.require_version("Gio", "2.0")
    from gi.repository import Adw, Gdk, Gio, GLib, Gtk

    _GTK = (Gtk, Adw, GLib, Gdk)
    GLib.set_prgname("com.winexe.safebox")
    GLib.set_application_name("SafeBox")
    Gtk.Window.set_default_icon_name("safebox")
    app = Adw.Application(
        application_id="com.winexe.safebox",
        flags=Gio.ApplicationFlags.HANDLES_COMMAND_LINE,
    )

    def _ensure_gui(application):
        active_window = application.get_active_window()
        if active_window is not None:
            active_window.present()
            return getattr(application, "_safebox_gui", None)
        gui = SafeBoxGUI(application)
        application._safebox_gui = gui
        gui.window.present()
        return gui

    def on_activate(application):
        _ensure_gui(application)

    def on_command_line(application, command_line):
        raw_args = command_line.get_arguments()[1:]
        import_paths = parse_gui_import_args(raw_args)
        gui = _ensure_gui(application)
        if gui is not None and import_paths:
            gui.enqueue_cli_import_paths(import_paths)
        return 0

    app.connect("activate", on_activate)
    app.connect("command-line", on_command_line)
    return app.run(sys.argv)


if __name__ == "__main__":
    main()
