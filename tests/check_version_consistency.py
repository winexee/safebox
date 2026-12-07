#!/usr/bin/env python3
# -*- coding: utf-8 -*-
"""Verify SafeBox release versions match across Cargo, packaging, and README files."""

import argparse
import json
import os
import re
import shutil
import subprocess
import sys

try:
    import tomllib
except ModuleNotFoundError:  # pragma: no cover - Python < 3.11 fallback
    tomllib = None

SEMVER_RE = re.compile(r"^\d+\.\d+\.\d+$")


def _load_toml(text):
    if tomllib is not None:
        return tomllib.loads(text)
    data = {}
    section = None
    current_pkg = None
    for raw_line in text.splitlines():
        line = raw_line.split("#", 1)[0].strip()
        if not line:
            continue
        if line == "[[package]]":
            package_list = data.setdefault("package", [])
            current_pkg = {}
            package_list.append(current_pkg)
            section = None
            continue
        if line.startswith("[") and line.endswith("]"):
            section = line[1:-1].strip()
            current_pkg = None
            continue
        if "=" not in line:
            continue
        key, value = [part.strip() for part in line.split("=", 1)]
        if value in ("true", "false"):
            parsed = value == "true"
        elif value.startswith(('"', "'")) and value.endswith(('"', "'")) and len(value) >= 2:
            parsed = value[1:-1]
        else:
            parsed = value

        target = current_pkg if current_pkg is not None else data
        if current_pkg is None and section:
            for part in section.split("."):
                target = target.setdefault(part, {})
        key_parts = key.split(".")
        for part in key_parts[:-1]:
            target = target.setdefault(part, {})
        target[key_parts[-1]] = parsed
    return data


def _read_text(repo_root, rel_path):
    with open(os.path.join(repo_root, rel_path), encoding="utf-8") as handle:
        return handle.read()


def _resolve_crate_version(pkg_data, workspace_version, rel_path):
    raw_version = pkg_data.get("version")
    if isinstance(raw_version, str):
        return raw_version
    if isinstance(raw_version, dict) and raw_version.get("workspace") is True:
        if not workspace_version:
            raise ValueError(f"{rel_path}: uses version.workspace = true, but Cargo.toml [workspace.package].version is missing")
        return workspace_version
    return None


def _cargo_metadata_versions(repo_root):
    cargo = shutil.which("cargo")
    if not cargo:
        home_cargo = os.path.expanduser("~/.cargo/bin/cargo")
        if os.path.isfile(home_cargo) and os.access(home_cargo, os.X_OK):
            cargo = home_cargo
    if not cargo:
        return None
    res = subprocess.run(
        [cargo, "metadata", "--no-deps", "--offline", "--locked", "--format-version", "1"],
        cwd=repo_root,
        capture_output=True,
        text=True,
        check=False,
    )
    if res.returncode != 0:
        raise ValueError(f"cargo metadata failed: {res.stderr.strip() or res.stdout.strip()}")
    payload = json.loads(res.stdout)
    return {pkg["name"]: pkg["version"] for pkg in payload.get("packages", [])}


def collect_versions(repo_root):
    """Extract the declared SafeBox version from every tracked release manifest."""
    versions = {}

    root_cargo = _load_toml(_read_text(repo_root, "Cargo.toml"))
    ws_version = root_cargo.get("workspace", {}).get("package", {}).get("version")
    versions["Cargo.toml"] = ws_version

    for crate in ("safebox-core", "safebox-setup"):
        rel = f"crates/{crate}/Cargo.toml"
        crate_toml = _load_toml(_read_text(repo_root, rel))
        pkg = crate_toml.get("package", {})
        if pkg.get("name") != crate:
            raise ValueError(f"{rel}: expected package name {crate!r}, got {pkg.get('name')!r}")
        versions[rel] = _resolve_crate_version(pkg, ws_version, rel)

    metadata_versions = _cargo_metadata_versions(repo_root)
    if metadata_versions is not None:
        for crate in ("safebox-core", "safebox-setup"):
            if metadata_versions.get(crate) != versions[f"crates/{crate}/Cargo.toml"]:
                raise ValueError(
                    f"cargo metadata mismatch for {crate}: "
                    f"{metadata_versions.get(crate)!r} != {versions[f'crates/{crate}/Cargo.toml']!r}"
                )

    lock_data = _load_toml(_read_text(repo_root, "Cargo.lock"))
    lock_versions = {
        pkg.get("name"): pkg.get("version")
        for pkg in lock_data.get("package", [])
        if isinstance(pkg, dict) and pkg.get("name")
    }
    for crate in ("safebox-core", "safebox-setup"):
        versions[f"Cargo.lock ({crate})"] = lock_versions.get(crate)

    changelog_first = _read_text(repo_root, "debian/changelog").splitlines()[0].strip()
    changelog_match = re.match(r"^safebox \((\d+\.\d+\.\d+)-[^)]+\)", changelog_first)
    versions["debian/changelog"] = changelog_match.group(1) if changelog_match else None

    pkgbuild_text = _read_text(repo_root, "packaging/arch/PKGBUILD")
    pkgver_match = re.search(
        r"^pkgver=['\"]?(\d+\.\d+\.\d+)['\"]?$", pkgbuild_text, flags=re.MULTILINE
    )
    versions["packaging/arch/PKGBUILD"] = pkgver_match.group(1) if pkgver_match else None

    snap_text = _read_text(repo_root, "snap/snapcraft.yaml")
    snap_match = re.search(
        r"^version:\s*['\"]?(\d+\.\d+\.\d+)['\"]?\s*$", snap_text, flags=re.MULTILINE
    )
    versions["snap/snapcraft.yaml"] = snap_match.group(1) if snap_match else None

    for readme in ("README.md", "README.en.md"):
        readme_text = _read_text(repo_root, readme)
        badge_match = re.search(r"Release-v(\d+\.\d+\.\d+)", readme_text)
        versions[readme] = badge_match.group(1) if badge_match else None

    state_text = _read_text(repo_root, "usr/share/safebox/safebox_gui_state.py")
    state_match = re.search(
        r'^FALLBACK_APP_VERSION\s*=\s*["\'](\d+\.\d+\.\d+)["\']$',
        state_text,
        flags=re.MULTILINE,
    )
    versions["usr/share/safebox/safebox_gui_state.py"] = (
        state_match.group(1) if state_match else None
    )

    return versions


def check_versions(repo_root, expected_tag=None):
    """Validate that all tracked manifests share the same semver version."""
    versions = collect_versions(repo_root)
    missing = [name for name, ver in versions.items() if not ver or not SEMVER_RE.match(ver)]
    unique_versions = sorted({ver for ver in versions.values() if ver})

    errors = []
    if missing:
        errors.append(f"Missing or malformed versions in: {', '.join(missing)}")
    if len(unique_versions) != 1:
        details = ", ".join(f"{name}={ver}" for name, ver in versions.items())
        errors.append(f"Version mismatch across files ({details})")

    if expected_tag:
        normalized_tag = expected_tag[1:] if expected_tag.startswith("v") else expected_tag
        if unique_versions and unique_versions != [normalized_tag]:
            errors.append(
                f"Tag version {normalized_tag!r} does not match manifest version {unique_versions[0]!r}"
            )

    if errors:
        raise ValueError("; ".join(errors))
    return unique_versions[0], versions


def main(argv=None):
    parser = argparse.ArgumentParser(
        description="Verify SafeBox version consistency across Cargo, packaging, and README files."
    )
    parser.add_argument(
        "--root",
        default=os.path.dirname(os.path.dirname(os.path.abspath(__file__))),
        help="Path to repository root (defaults to parent of tests/)",
    )
    parser.add_argument(
        "--tag",
        default=None,
        help="Optional release tag (e.g. v2.1.0) that must also match",
    )
    args = parser.parse_args(argv)

    try:
        version, versions = check_versions(args.root, expected_tag=args.tag)
    except (OSError, ValueError) as error:
        print(f"ERROR: {error}", file=sys.stderr)
        return 1

    print(f"Version consistency check passed: {version} ({len(versions)} checks)")
    for label, value in versions.items():
        print(f"  - {label}: {value}")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
