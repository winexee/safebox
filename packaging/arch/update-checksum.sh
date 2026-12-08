#!/usr/bin/env bash
set -euo pipefail

# Fetches the release tarball referenced by packaging/arch/PKGBUILD and updates
# sha256sums in place. Supports --tarball <path> for offline verification.

SCRIPT_DIR="$(cd "$(dirname "$(readlink -f "${BASH_SOURCE[0]}")")" && pwd)"
PKGBUILD_PATH="${SCRIPT_DIR}/PKGBUILD"
TARBALL_PATH=""

usage() {
    cat <<'EOF'
Usage: update-checksum.sh [--pkgbuild <path>] [--tarball <path>]

Fetch the upstream source tarball for PKGBUILD's pkgver (or hash a local
--tarball file) and update sha256sums in PKGBUILD.
EOF
}

while [ "$#" -gt 0 ]; do
    case "$1" in
        --pkgbuild)
            [ "$#" -ge 2 ] || { echo "Missing value for --pkgbuild" >&2; exit 2; }
            PKGBUILD_PATH="$2"
            shift 2
            ;;
        --tarball)
            [ "$#" -ge 2 ] || { echo "Missing value for --tarball" >&2; exit 2; }
            TARBALL_PATH="$2"
            shift 2
            ;;
        --help|-h)
            usage
            exit 0
            ;;
        *)
            echo "Unknown option: $1" >&2
            usage >&2
            exit 2
            ;;
    esac
done

if [ ! -f "$PKGBUILD_PATH" ]; then
    echo "PKGBUILD not found: $PKGBUILD_PATH" >&2
    exit 1
fi

pkgver="$(sed -n 's/^pkgver=//p' "$PKGBUILD_PATH" | head -n 1 | tr -d "'\"" )"
url="$(sed -n 's/^url=//p' "$PKGBUILD_PATH" | head -n 1 | tr -d "'\"" )"
if [ -z "$pkgver" ] || [ -z "$url" ]; then
    echo "Could not parse pkgver/url from $PKGBUILD_PATH" >&2
    exit 1
fi

tmp_tarball=""
cleanup() {
    if [ -n "$tmp_tarball" ] && [ -f "$tmp_tarball" ]; then
        rm -f "$tmp_tarball"
    fi
}
trap cleanup EXIT

if [ -n "$TARBALL_PATH" ]; then
    if [ ! -f "$TARBALL_PATH" ]; then
        echo "Tarball not found: $TARBALL_PATH" >&2
        exit 1
    fi
    target_tarball="$TARBALL_PATH"
else
    tarball_url="${url%/}/archive/refs/tags/v${pkgver}.tar.gz"
    tmp_tarball="$(mktemp)"
    curl -fsSL "$tarball_url" -o "$tmp_tarball"
    target_tarball="$tmp_tarball"
fi

digest="$(sha256sum "$target_tarball" | awk '{print $1}')"
if ! [[ "$digest" =~ ^[0-9a-f]{64}$ ]]; then
    echo "Invalid SHA-256 digest: $digest" >&2
    exit 1
fi

python3 - "$PKGBUILD_PATH" "$digest" <<'PY'
import pathlib
import re
import sys

path = pathlib.Path(sys.argv[1])
digest = sys.argv[2]
content = path.read_text(encoding="utf-8")
updated, count = re.subn(
    r"^sha256sums=\([^)]*\)$",
    f"sha256sums=('{digest}')",
    content,
    count=1,
    flags=re.MULTILINE,
)
if count != 1:
    raise SystemExit(f"Expected single sha256sums line in {path}, found {count}")
path.write_text(updated, encoding="utf-8")
PY

echo "Updated ${PKGBUILD_PATH} sha256sums to ${digest} (v${pkgver})"
