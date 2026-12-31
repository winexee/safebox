#!/usr/bin/env bash
# Build SafeBox pre-baked, zero-Snap Debian stable SquashFS RootFS image.
# Usage: sudo ./scripts/build-rootfs.sh [--comp zstd|xz] [--suite bookworm] [--output usr/share/safebox/rootfs.squashfs]
set -euo pipefail
umask 022

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
REPO_ROOT="$(cd "${SCRIPT_DIR}/.." && pwd)"

COMP="zstd"
SUITE="bookworm"
MIRROR="${SAFEBOX_DEBIAN_MIRROR:-http://deb.debian.org/debian}"
SECURITY_MIRROR="${SAFEBOX_DEBIAN_SECURITY_MIRROR:-https://deb.debian.org/debian-security}"
OUTPUT="${REPO_ROOT}/usr/share/safebox/rootfs.squashfs"
MANIFEST_OUTPUT=""
REPACK_FROM=""
MAX_IMAGE_BYTES=$((2 * 1024 * 1024 * 1024 - 64 * 1024 * 1024)) # Leave 64 MiB headroom under 2 GiB GitHub Release asset limit

while [ $# -gt 0 ]; do
    case "$1" in
        --comp)
            COMP="${2:?--comp requires zstd or xz}"
            shift 2
            ;;
        --comp=*)
            COMP="${1#--comp=}"
            shift
            ;;
        --suite)
            SUITE="${2:?--suite requires a Debian suite name}"
            shift 2
            ;;
        --suite=*)
            SUITE="${1#--suite=}"
            shift
            ;;
        --output)
            OUTPUT="${2:?--output requires a target file path}"
            shift 2
            ;;
        --output=*)
            OUTPUT="${1#--output=}"
            shift
            ;;
        --manifest-output)
            MANIFEST_OUTPUT="${2:?--manifest-output requires a target file path}"
            shift 2
            ;;
        --manifest-output=*)
            MANIFEST_OUTPUT="${1#--manifest-output=}"
            shift
            ;;
        --repack-configs)
            REPACK_FROM="${2:?--repack-configs requires an existing SquashFS image path}"
            shift 2
            ;;
        --repack-configs=*)
            REPACK_FROM="${1#--repack-configs=}"
            shift
            ;;
        -h|--help)
            printf 'Usage: sudo %s [--comp zstd|xz] [--suite bookworm] [--output <path>] [--manifest-output <path>] [--repack-configs <existing.squashfs>]\n' "$0"
            exit 0
            ;;
        *)
            printf '[ERROR] Unknown option: %s\n' "$1" >&2
            exit 2
            ;;
    esac
done

suite_has_security_updates() {
    case "$1" in
        unstable|sid) return 1 ;;
        *) return 0 ;;
    esac
}

case "$COMP" in
    zstd|xz) ;;
    *)
        printf '[ERROR] Unsupported SquashFS compressor "%s" (expected zstd or xz).\n' "$COMP" >&2
        exit 2
        ;;
esac

if [ -z "$REPACK_FROM" ] && [ "$(id -u)" -ne 0 ]; then
    printf '[ERROR] Full bootstrap build-rootfs.sh must be run as root (e.g. sudo ./scripts/build-rootfs.sh).\n' >&2
    exit 1
fi

if ! command -v mksquashfs >/dev/null 2>&1; then
    printf '[ERROR] mksquashfs is missing (install squashfs-tools).\n' >&2
    exit 1
fi

BOOTSTRAP_TOOL=""
if [ -n "$REPACK_FROM" ]; then
    if [ ! -r "$REPACK_FROM" ]; then
        printf '[ERROR] SquashFS source image not readable: %s\n' "$REPACK_FROM" >&2
        exit 1
    fi
    if ! command -v unsquashfs >/dev/null 2>&1; then
        printf '[ERROR] unsquashfs is missing (install squashfs-tools).\n' >&2
        exit 1
    fi
elif command -v mmdebstrap >/dev/null 2>&1; then
    BOOTSTRAP_TOOL="mmdebstrap"
elif command -v debootstrap >/dev/null 2>&1; then
    BOOTSTRAP_TOOL="debootstrap"
else
    printf '[ERROR] Neither mmdebstrap nor debootstrap is installed.\n' >&2
    exit 1
fi

WORK_DIR="$(mktemp -d "${TMPDIR:-/var/tmp}/safebox-rootfs-build.XXXXXX")"
ROOTFS_DIR="${WORK_DIR}/rootfs"
mkdir -p "$ROOTFS_DIR"

cleanup() {
    for mp in dev/pts dev proc sys run; do
        if mountpoint -q "${ROOTFS_DIR}/${mp}" 2>/dev/null; then
            umount -lf "${ROOTFS_DIR}/${mp}" 2>/dev/null || true
        fi
    done
    rm -rf "$WORK_DIR"
}
trap cleanup EXIT INT TERM

ORIG_PF="${WORK_DIR}/orig.pf"
REPACK_PF="${WORK_DIR}/repack.pf"
PF_ARGS=()

if [ -n "$REPACK_FROM" ]; then
    printf '[1-3/6] Extracting existing SquashFS (%s) and capturing system UID/GID table...\n' "$REPACK_FROM"
    unsquashfs -pf "$ORIG_PF" "$REPACK_FROM" >/dev/null
    unsquashfs -f -no-xattrs -d "$ROOTFS_DIR" "$REPACK_FROM" >/dev/null
    run_in_chroot() {
        if [ "$(id -u)" -eq 0 ]; then
            DEBIAN_FRONTEND=noninteractive LC_ALL=C.UTF-8 LANG=C.UTF-8 chroot "$ROOTFS_DIR" "$@"
        elif command -v bwrap >/dev/null 2>&1; then
            bwrap --unshare-user --uid 0 --gid 0 --bind "$ROOTFS_DIR" / --proc /proc --dev /dev --setenv LC_ALL C.UTF-8 --setenv LANG C.UTF-8 --setenv PATH /usr/sbin:/usr/bin:/sbin:/bin "$@"
        else
            return 1
        fi
    }
else
printf '[1/6] Bootstrapping Debian %s (--variant=minbase) via %s...\n' "$SUITE" "$BOOTSTRAP_TOOL"
HOST_DEBIAN_KEYRING="/usr/share/keyrings/debian-archive-keyring.gpg"
if [ ! -r "$HOST_DEBIAN_KEYRING" ]; then
    printf '[ERROR] Host Debian archive keyring not found (%s); install debian-archive-keyring.\n' "$HOST_DEBIAN_KEYRING" >&2
    exit 1
fi
if [ "$BOOTSTRAP_TOOL" = "mmdebstrap" ]; then
    mmdebstrap --variant=minbase \
        --aptopt='Acquire::Retries "3"' \
        --aptopt='APT::Install-Recommends "0"' \
        --aptopt='APT::Install-Suggests "0"' \
        --include=apt,ca-certificates,debian-archive-keyring,gpgv,locales \
        "$SUITE" "$ROOTFS_DIR" "deb [signed-by=${HOST_DEBIAN_KEYRING}] ${MIRROR} ${SUITE} main"
else
    debootstrap --variant=minbase \
        --keyring="$HOST_DEBIAN_KEYRING" \
        --include=apt,ca-certificates,debian-archive-keyring,gpgv,locales \
        "$SUITE" "$ROOTFS_DIR" "$MIRROR"
fi

CHROOT_DEBIAN_KEYRING="/usr/share/keyrings/debian-archive-keyring.gpg"
if [ ! -r "${ROOTFS_DIR}${CHROOT_DEBIAN_KEYRING}" ]; then
    printf '[FATAL] Debian archive keyring missing inside chroot: %s\n' "$CHROOT_DEBIAN_KEYRING" >&2
    exit 1
fi
rm -f "${ROOTFS_DIR}/etc/apt/sources.list.d/"*.list "${ROOTFS_DIR}/etc/apt/sources.list.d/"*.sources
{
    printf 'deb [signed-by=%s] %s %s main\n' "$CHROOT_DEBIAN_KEYRING" "$MIRROR" "$SUITE"
    if suite_has_security_updates "$SUITE"; then
        printf 'deb [signed-by=%s] %s %s-updates main\n' "$CHROOT_DEBIAN_KEYRING" "$MIRROR" "$SUITE"
        printf 'deb [signed-by=%s] %s %s-security main\n' "$CHROOT_DEBIAN_KEYRING" "$SECURITY_MIRROR" "$SUITE"
    fi
} > "${ROOTFS_DIR}/etc/apt/sources.list"

printf '[2/6] Enforcing anti-Snap APT pinning and --no-install-recommends...\n'
mkdir -p "${ROOTFS_DIR}/etc/apt/preferences.d" "${ROOTFS_DIR}/etc/apt/apt.conf.d"
install -m 0644 "${REPO_ROOT}/packaging/rootfs/apt-no-snap.pref" \
    "${ROOTFS_DIR}/etc/apt/preferences.d/no-snapd.pref"
cat > "${ROOTFS_DIR}/etc/apt/apt.conf.d/99safebox-minimal" << 'EOF'
APT::Install-Recommends "false";
APT::Install-Suggests "false";
Dpkg::Options { "--force-confdef"; "--force-confold"; };
EOF

cat > "${ROOTFS_DIR}/usr/sbin/policy-rc.d" << 'EOF'
#!/bin/sh
exit 101
EOF
chmod 0755 "${ROOTFS_DIR}/usr/sbin/policy-rc.d"

mount -t proc proc "${ROOTFS_DIR}/proc"
mount -t sysfs sys "${ROOTFS_DIR}/sys"
mount --bind /dev "${ROOTFS_DIR}/dev"
if [ -d /dev/pts ]; then
    mkdir -p "${ROOTFS_DIR}/dev/pts"
    mount --bind /dev/pts "${ROOTFS_DIR}/dev/pts"
fi

run_in_chroot() {
    DEBIAN_FRONTEND=noninteractive LC_ALL=C.UTF-8 LANG=C.UTF-8 \
        chroot "$ROOTFS_DIR" "$@"
}

sed -i 's/^# *\(en_US\.UTF-8 UTF-8\)/\1/; s/^# *\(tr_TR\.UTF-8 UTF-8\)/\1/' "${ROOTFS_DIR}/etc/locale.gen" || true
grep -qxF 'en_US.UTF-8 UTF-8' "${ROOTFS_DIR}/etc/locale.gen" || printf 'en_US.UTF-8 UTF-8\n' >> "${ROOTFS_DIR}/etc/locale.gen"
grep -qxF 'tr_TR.UTF-8 UTF-8' "${ROOTFS_DIR}/etc/locale.gen" || printf 'tr_TR.UTF-8 UTF-8\n' >> "${ROOTFS_DIR}/etc/locale.gen"
run_in_chroot locale-gen

printf '[3/6] Applying Debian security/point updates and installing XFCE, pure .deb Firefox ESR, lightweight apps, and dark themes...\n'
run_in_chroot apt-get update
run_in_chroot apt-get upgrade -y --no-install-recommends
# Install policykit-1-gnome first so apt never pulls gnome-shell / mutter.
run_in_chroot apt-get install -y --no-install-recommends policykit-1-gnome

PACKAGES=(
    # Core X11, D-Bus, Mesa software rendering, dconf, utilities
    dbus
    dbus-x11
    x11-xserver-utils
    x11-utils
    mesa-utils
    libgl1-mesa-dri
    dconf-cli
    gsettings-desktop-schemas
    xdg-utils
    procps
    gvfs
    libglib2.0-bin
    # XFCE desktop (minimal, lightweight, no Cinnamon)
    xfce4-session
    xfce4-panel
    xfwm4
    xfdesktop4
    xfce4-settings
    xfce4-whiskermenu-plugin
    xfce4-terminal
    thunar
    # Pure .deb browser (NO Snap)
    firefox-esr
    firefox-esr-l10n-tr
    # Lightweight daily applications
    mousepad
    ristretto
    xarchiver
    unzip
    qpdfview
    galculator
    xfce4-taskmanager
    # Pre-baked dark theme, icons, cursor, Turkish-ready fonts
    arc-theme
    papirus-icon-theme
    dmz-cursor-theme
    fonts-noto-core
    fonts-dejavu-core
)
run_in_chroot apt-get install -y --no-install-recommends "${PACKAGES[@]}"
fi # end full-bootstrap vs --repack-configs branch

if [ ! -e "${ROOTFS_DIR}/usr/bin/firefox" ] && [ -x "${ROOTFS_DIR}/usr/bin/firefox-esr" ]; then
    ln -sf firefox-esr "${ROOTFS_DIR}/usr/bin/firefox"
fi
if [ ! -e "${ROOTFS_DIR}/usr/share/applications/firefox.desktop" ] && [ -f "${ROOTFS_DIR}/usr/share/applications/firefox-esr.desktop" ]; then
    ln -sf firefox-esr.desktop "${ROOTFS_DIR}/usr/share/applications/firefox.desktop"
fi

printf '[4/6] Verifying zero-Snap guarantee and native .deb Firefox binary...\n'
# Intentional single-quoted dpkg-query format string.
# shellcheck disable=SC2016
if snap_status=$(run_in_chroot dpkg-query -W -f='${Status}\n' snapd 2>/dev/null) \
    && [[ "$snap_status" == *'install ok installed'* ]]; then
    printf '[FATAL] snapd was detected inside RootFS! Aborting build.\n' >&2
    exit 1
fi
if [ -e "${ROOTFS_DIR}/usr/bin/snap" ] || [ -d "${ROOTFS_DIR}/snap" ]; then
    printf '[FATAL] /usr/bin/snap or /snap found inside RootFS! Aborting build.\n' >&2
    exit 1
fi
FIREFOX_REAL_BIN="${ROOTFS_DIR}/usr/lib/firefox-esr/firefox-esr"
if [ ! -x "$FIREFOX_REAL_BIN" ]; then
    printf '[FATAL] Real Firefox ESR binary (%s) is missing! Aborting build.\n' "$FIREFOX_REAL_BIN" >&2
    exit 1
fi
ELF_MAGIC=$(od -An -N4 -tx1 "$FIREFOX_REAL_BIN" | tr -d ' \n')
if [ "$ELF_MAGIC" != "7f454c46" ]; then
    printf '[FATAL] %s is not a native ELF binary! Aborting build.\n' "$FIREFOX_REAL_BIN" >&2
    exit 1
fi
for ff_wrapper in "${ROOTFS_DIR}/usr/bin/firefox" "${ROOTFS_DIR}/usr/bin/firefox-esr"; do
    if [ -f "$ff_wrapper" ] && LC_ALL=C grep -qiE 'snap run|/snap/bin|Requires snapd' "$ff_wrapper" 2>/dev/null; then
        printf '[FATAL] %s appears to be a Snap stub wrapper! Aborting build.\n' "$ff_wrapper" >&2
        exit 1
    fi
done
for required_bin in bash gio xfce4-session startxfce4 xfce4-panel xfwm4 xfdesktop xfce4-terminal thunar firefox-esr mousepad ristretto xarchiver qpdfview galculator xfce4-taskmanager; do
    # Intentional single-quoted subshell; $1 is expanded inside chroot sh -c.
    # shellcheck disable=SC2016
    if ! run_in_chroot sh -c 'command -v "$1" >/dev/null 2>&1' _ "$required_bin"; then
        printf '[FATAL] Required binary missing in RootFS: %s\n' "$required_bin" >&2
        exit 1
    fi
done

printf '[5/6] Applying pre-baked dark theme, wallpaper, XFCE skel, and dconf defaults...\n'
mkdir -p "${ROOTFS_DIR}/usr/share/backgrounds/safebox"
python3 "${REPO_ROOT}/packaging/rootfs/generate-wallpaper.py" \
    "${ROOTFS_DIR}/usr/share/backgrounds/safebox/safebox-wallpaper.png"
chmod 0644 "${ROOTFS_DIR}/usr/share/backgrounds/safebox/safebox-wallpaper.png"

mkdir -p "${ROOTFS_DIR}/usr/share/icons/hicolor/scalable/apps"
install -m 0644 "${REPO_ROOT}/usr/share/icons/hicolor/scalable/apps/safebox.svg" \
    "${ROOTFS_DIR}/usr/share/icons/hicolor/scalable/apps/safebox.svg"

mkdir -p "${ROOTFS_DIR}/etc/skel/.config"
cp -a "${REPO_ROOT}/packaging/rootfs/skel/.config/." "${ROOTFS_DIR}/etc/skel/.config/"

mkdir -p "${ROOTFS_DIR}/etc/skel/.config/gtk-3.0" "${ROOTFS_DIR}/etc/skel/.config/gtk-4.0"
for gtk_dir in "${ROOTFS_DIR}/etc/skel/.config/gtk-3.0" "${ROOTFS_DIR}/etc/skel/.config/gtk-4.0"; do
    cat > "${gtk_dir}/settings.ini" << 'EOF'
[Settings]
gtk-theme-name=Arc-Dark
gtk-icon-theme-name=Papirus-Dark
gtk-cursor-theme-name=DMZ-White
gtk-font-name=Noto Sans 10
gtk-application-prefer-dark-theme=1
EOF
done

mkdir -p "${ROOTFS_DIR}/etc/dconf/profile" "${ROOTFS_DIR}/etc/dconf/db/local.d"
cat > "${ROOTFS_DIR}/etc/dconf/profile/user" << 'EOF'
user-db:user
system-db:local
EOF
cat > "${ROOTFS_DIR}/etc/dconf/db/local.d/00-safebox" << 'EOF'
[org/gnome/desktop/interface]
color-scheme='prefer-dark'
gtk-theme='Arc-Dark'
icon-theme='Papirus-Dark'
cursor-theme='DMZ-White'
font-name='Noto Sans 10'
EOF
chmod 0644 "${ROOTFS_DIR}/etc/dconf/db/local.d/00-safebox"
run_in_chroot dconf update

mkdir -p "${ROOTFS_DIR}/etc/firefox-esr/policies"
cat > "${ROOTFS_DIR}/etc/firefox-esr/policies/policies.json" << 'EOF'
{
  "policies": {
    "DisableAppUpdate": true,
    "DontCheckDefaultBrowser": true,
    "NoDefaultBookmarks": true,
    "OverrideFirstRunPage": "",
    "OverridePostUpdatePage": ""
  }
}
EOF
cat > "${ROOTFS_DIR}/etc/firefox-esr/safebox.js" << 'EOF'
pref("gfx.webrender.software", true);
pref("layers.acceleration.disabled", true);
pref("browser.shell.checkDefaultBrowser", false);
pref("datareporting.healthreport.uploadEnabled", false);
pref("toolkit.telemetry.enabled", false);
EOF

if [ -z "$REPACK_FROM" ] && suite_has_security_updates "$SUITE"; then
    for req_repo in "signed-by=" "${SUITE}-updates main" "${SUITE}-security main"; do
        if ! grep -qF "$req_repo" "${ROOTFS_DIR}/etc/apt/sources.list"; then
            printf '[FATAL] Required APT security/updates entry missing from /etc/apt/sources.list: %s\n' "$req_repo" >&2
            exit 1
        fi
    done
fi

BUILD_DATE_UTC="$(date -u +%Y-%m-%dT%H:%M:%SZ)"
{
    printf 'suite=%s\n' "$SUITE"
    printf 'build_date_utc=%s\n' "$BUILD_DATE_UTC"
    printf 'compressor=%s\n' "$COMP"
    printf 'mirror=%s\n' "$MIRROR"
    if suite_has_security_updates "$SUITE"; then
        printf 'security_mirror=%s\n' "$SECURITY_MIRROR"
    fi
} > "${ROOTFS_DIR}/etc/safebox-rootfs-build.info"
chmod 0644 "${ROOTFS_DIR}/etc/safebox-rootfs-build.info"

# Intentional single-quoted dpkg-query format string.
# shellcheck disable=SC2016
run_in_chroot dpkg-query -W -f='${Package}\t${Version}\t${Architecture}\n' | LC_ALL=C sort > "${ROOTFS_DIR}/etc/safebox-rootfs-manifest.txt"
chmod 0644 "${ROOTFS_DIR}/etc/safebox-rootfs-manifest.txt"
if [ -n "$MANIFEST_OUTPUT" ]; then
    mkdir -p "$(dirname "$MANIFEST_OUTPUT")"
    cp "${ROOTFS_DIR}/etc/safebox-rootfs-manifest.txt" "$MANIFEST_OUTPUT"
    chmod 0644 "$MANIFEST_OUTPUT"
fi

rm -f "${ROOTFS_DIR:?}/usr/sbin/policy-rc.d"
if [ -z "$REPACK_FROM" ]; then
    run_in_chroot apt-get clean
fi
rm -rf "${ROOTFS_DIR:?}/var/lib/apt/lists/"* \
       "${ROOTFS_DIR:?}/var/cache/apt/archives/"*.deb \
       "${ROOTFS_DIR:?}/var/cache/apt/archives/partial/"* \
       "${ROOTFS_DIR:?}/var/cache/apt/"*.bin \
       "${ROOTFS_DIR:?}/tmp/"* \
       "${ROOTFS_DIR:?}/var/tmp/"* \
       "${ROOTFS_DIR:?}/var/log/"*.log
if [ -d "${ROOTFS_DIR:?}/var/log" ]; then
    find "${ROOTFS_DIR:?}/var/log" -type f -delete
fi

for mp in dev/pts dev proc sys run; do
    if mountpoint -q "${ROOTFS_DIR}/${mp}" 2>/dev/null; then
        umount -lf "${ROOTFS_DIR}/${mp}"
    fi
done
# Ensure /dev contains no privileged char/block device nodes so unprivileged unsquashfs always succeeds
rm -rf "${ROOTFS_DIR:?}/dev/"*

ROOTFS="${ROOTFS_DIR:?ROOTFS_DIR must not be empty}"
case "$ROOTFS" in
    ""|"/"|"/etc"|"/var")
        printf '[FATAL] Unsafe ROOTFS path "%s"; aborting.\n' "$ROOTFS" >&2
        exit 1
        ;;
esac
if [ "$(id -u)" -eq 0 ]; then
    chown -R root:root "${ROOTFS:?}/etc/skel"
fi
# Ensure all bwrap /etc bind-mount targets exist as real regular files (never symlinks) inside read-only SquashFS.
if [ -L "${ROOTFS:?}/etc/os-release" ] && [ -f "${ROOTFS:?}/usr/lib/os-release" ]; then
    cp --remove-destination "${ROOTFS:?}/usr/lib/os-release" "${ROOTFS:?}/etc/os-release"
    chmod 0644 "${ROOTFS:?}/etc/os-release"
fi
for etc_target in passwd group shadow nsswitch.conf os-release; do
    if [ -L "${ROOTFS:?}/etc/${etc_target}" ]; then
        rm -f "${ROOTFS:?}/etc/${etc_target}"
    fi
    if [ ! -f "${ROOTFS:?}/etc/${etc_target}" ]; then
        : > "${ROOTFS:?}/etc/${etc_target}"
        chmod 0644 "${ROOTFS:?}/etc/${etc_target}"
    fi
done
# Always overwrite host-derived identity/resolver files deterministically so build-host data never leaks.
rm -f "${ROOTFS:?}/etc/hostname" "${ROOTFS:?}/etc/hosts" "${ROOTFS:?}/etc/resolv.conf"
printf 'safebox-sandbox\n' > "${ROOTFS:?}/etc/hostname"
printf '127.0.0.1\tlocalhost\n127.0.1.1\tsafebox-sandbox\n::1\t\tlocalhost ip6-localhost ip6-loopback\n' > "${ROOTFS:?}/etc/hosts"
: > "${ROOTFS:?}/etc/resolv.conf"
if [ "$(id -u)" -eq 0 ]; then
    chown root:root "${ROOTFS:?}/etc/hostname" "${ROOTFS:?}/etc/hosts" "${ROOTFS:?}/etc/resolv.conf"
fi
chmod 0644 "${ROOTFS:?}/etc/hostname" "${ROOTFS:?}/etc/hosts" "${ROOTFS:?}/etc/resolv.conf"
# Unlink first so an absolute symlink (/var/lib/dbus/machine-id -> /etc/machine-id) can NEVER truncate the host file,
# and keep both as real 0-byte regular files for mounts.rs bind-mount targets.
rm -f "${ROOTFS:?}/etc/machine-id" "${ROOTFS:?}/var/lib/dbus/machine-id"
mkdir -p "${ROOTFS:?}/var/lib/dbus"
: > "${ROOTFS:?}/etc/machine-id"
: > "${ROOTFS:?}/var/lib/dbus/machine-id"
truncate -s 0 "${ROOTFS:?}/etc/machine-id"
truncate -s 0 "${ROOTFS:?}/var/lib/dbus/machine-id"
if [ "$(id -u)" -eq 0 ]; then
    chown root:root "${ROOTFS:?}/etc/machine-id" "${ROOTFS:?}/var/lib/dbus/machine-id"
fi
chmod 0444 "${ROOTFS:?}/etc/machine-id"
chmod 0644 "${ROOTFS:?}/var/lib/dbus/machine-id"

printf 'SafeBox Debian %s RootFS\n' "$SUITE" > "${ROOTFS:?}/.safebox-rootfs-complete"
chmod 0644 "${ROOTFS:?}/.safebox-rootfs-complete"

if [ -n "$REPACK_FROM" ] && [ "$(id -u)" -ne 0 ]; then
    python3 - "$ROOTFS" "$ORIG_PF" "$REPACK_PF" << 'PY'
import os, stat, sys

rootfs, orig_pf, repack_pf = sys.argv[1], sys.argv[2], sys.argv[3]
host_uid = os.getuid()
host_gid = os.getgid()


def unescape_pf_path(raw_path):
    out = []
    i = 0
    length = len(raw_path)
    while i < length:
        if raw_path[i] == "\\" and i + 1 < length:
            out.append(raw_path[i + 1])
            i += 2
        else:
            out.append(raw_path[i])
            i += 1
    return "".join(out)


def escape_pf_path(path):
    return path.replace("\\", "\\\\").replace(" ", "\\ ")


def sanitize_id(value, host_value):
    if value == host_value or 1000 <= value < 65534:
        return 0
    return value


orig_meta = {}
with open(orig_pf, "r", encoding="utf-8", errors="surrogateescape") as fh:
    for raw in fh:
        line = raw.rstrip("\n")
        if not line or line.startswith("#") or line.startswith("/ "):
            continue
        # Format from unsquashfs -pf: "<relpath> <TYPE> <time> <octal_mode> <uid> <gid> [rest...]"
        parts = line.split(" ")
        for idx, tok in enumerate(parts):
            if tok in ("D", "R", "S") and idx >= 1 and idx + 4 < len(parts):
                raw_rel = " ".join(parts[:idx])
                mode_s, uid_s, gid_s = parts[idx + 2], parts[idx + 3], parts[idx + 4]
                if mode_s.isdigit() and uid_s.isdigit() and gid_s.isdigit():
                    rel = unescape_pf_path(raw_rel)
                    orig_meta[rel] = (
                        tok,
                        mode_s,
                        sanitize_id(int(uid_s), host_uid),
                        sanitize_id(int(gid_s), host_gid),
                    )
                    break

out_lines = []
for dirpath, dirnames, filenames in os.walk(rootfs, followlinks=False):
    dirnames.sort()
    filenames.sort()
    entries = [(d, True) for d in dirnames] + [(f, False) for f in filenames]
    for name, _ in entries:
        full = os.path.join(dirpath, name)
        rel = os.path.relpath(full, rootfs)
        st = os.lstat(full)
        pf_rel = escape_pf_path(rel)
        if stat.S_ISLNK(st.st_mode):
            target = os.readlink(full)
            _, _, uid, gid = orig_meta.get(rel, ("S", "777", 0, 0))
            if rel == "etc/skel" or rel.startswith("etc/skel/"):
                uid, gid = 0, 0
            os.unlink(full)
            out_lines.append(f"{pf_rel} s 777 {uid} {gid} {target}")
        elif stat.S_ISDIR(st.st_mode) or stat.S_ISREG(st.st_mode):
            cur_mode = f"{stat.S_IMODE(st.st_mode):o}"
            if rel in orig_meta and orig_meta[rel][0] in ("D", "R"):
                _, orig_mode, uid, gid = orig_meta[rel]
                # Keep exact mode/uid/gid for Debian system files unless overridden below
                mode = orig_mode
            else:
                mode, uid, gid = cur_mode, 0, 0
            if rel == "etc/skel" or rel.startswith("etc/skel/"):
                mode, uid, gid = cur_mode, 0, 0
            elif rel == "etc/machine-id":
                mode, uid, gid = "444", 0, 0
            elif rel in (
                "var/lib/dbus/machine-id",
                "etc/os-release",
                "etc/hostname",
                "etc/hosts",
                "etc/resolv.conf",
                "etc/safebox-rootfs-build.info",
                "etc/safebox-rootfs-manifest.txt",
                ".safebox-rootfs-complete",
            ):
                mode, uid, gid = "644", 0, 0
            out_lines.append(f"{pf_rel} m {mode} {uid} {gid}")

with open(repack_pf, "w", encoding="utf-8", errors="surrogateescape") as out:
    out.write("\n".join(out_lines) + "\n")
PY
    PF_ARGS=(-all-root -pseudo-override -pf "$REPACK_PF")
fi

printf '[6/6] Packing SquashFS image (%s) -> %s ...\n' "$COMP" "$OUTPUT"
mkdir -p "$(dirname "$OUTPUT")"
TEMP_OUTPUT="${OUTPUT}.tmp.$$"
rm -f "$TEMP_OUTPUT"
if [ "$COMP" = "zstd" ]; then
    mksquashfs "$ROOTFS_DIR" "$TEMP_OUTPUT" -root-mode 0755 -root-uid 0 -root-gid 0 "${PF_ARGS[@]}" -comp zstd -Xcompression-level 15 -b 1M -no-xattrs -noappend
else
    mksquashfs "$ROOTFS_DIR" "$TEMP_OUTPUT" -root-mode 0755 -root-uid 0 -root-gid 0 "${PF_ARGS[@]}" -comp xz -b 1M -no-xattrs -noappend
fi
chmod 0644 "$TEMP_OUTPUT"
if command -v unsquashfs >/dev/null 2>&1; then
    leaked_ids="$(unsquashfs -lln "$TEMP_OUTPUT" | awk '$2 ~ /^1000\// || $2 ~ /\/1000$/ {print; exit}' || true)"
    if [ -n "$leaked_ids" ]; then
        printf '[FATAL] Host UID/GID 1000 leaked into SquashFS image: %s\n' "$leaked_ids" >&2
        rm -f "$TEMP_OUTPUT"
        exit 1
    fi
fi
mv -f "$TEMP_OUTPUT" "$OUTPUT"

IMG_BYTES="$(stat -c '%s' "$OUTPUT")"
IMG_MIB="$((IMG_BYTES / (1024 * 1024)))"
printf '[OK] Built %s (%d MiB, compressor=%s)\n' "$OUTPUT" "$IMG_MIB" "$COMP"
if [ "$IMG_BYTES" -gt "$MAX_IMAGE_BYTES" ]; then
    printf '[ERROR] SquashFS image (%d MiB) exceeds safe 2 GiB GitHub Release budget! Retry with --comp xz.\n' "$IMG_MIB" >&2
    exit 1
fi
