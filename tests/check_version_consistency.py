#!/usr/bin/env python3
# -*- coding: utf-8 -*-
"""Verify SafeBox release versions match across Cargo, packaging, changelog, and docs."""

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
CHANGELOG_HEADER_RE = re.compile(
    r"^#{1,2}\s+[^\n]*?\bv(\d+\.\d+\.\d+)\b", flags=re.MULTILINE
)
DEBIAN_STANZA_RE = re.compile(
    r"^safebox \((\d+\.\d+\.\d+)-[^)]+\)", flags=re.MULTILINE
)
README_INSTALL_REF_PATTERNS = (
    re.compile(r"releases/tag/v(\d+\.\d+\.\d+)"),
    re.compile(r"archive/refs/tags/v(\d+\.\d+\.\d+)"),
    re.compile(r"\bsafebox[_-](\d+\.\d+\.\d+)(?:-[A-Za-z0-9.+~]+)?\.(?:deb|tar\.gz|snap|pkg\.tar\.zst)\b"),
)


def _semver_tuple(ver):
    return tuple(int(part) for part in ver.split("."))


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
            raise ValueError(
                f"{rel_path}: uses version.workspace = true, but Cargo.toml [workspace.package].version is missing"
            )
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


def _single_match_or_none(matches):
    """Return the unique match only when exactly one valid match is present."""
    if len(matches) != 1:
        return None
    return matches[0]


def collect_versions(repo_root):
    """Extract the declared SafeBox version from every tracked release manifest."""
    versions = {}

    root_cargo = _load_toml(_read_text(repo_root, "Cargo.toml"))
    ws_version = root_cargo.get("workspace", {}).get("package", {}).get("version")
    pkg_version = root_cargo.get("package", {}).get("version")
    if isinstance(pkg_version, str) and pkg_version != ws_version:
        raise ValueError(
            f"Cargo.toml [package].version ({pkg_version!r}) disagrees with [workspace.package].version ({ws_version!r})"
        )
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
    lock_versions_by_name = {}
    for pkg in lock_data.get("package", []):
        if isinstance(pkg, dict) and pkg.get("name"):
            lock_versions_by_name.setdefault(pkg["name"], []).append(pkg.get("version"))
    for crate in ("safebox-core", "safebox-setup"):
        versions[f"Cargo.lock ({crate})"] = _single_match_or_none(
            lock_versions_by_name.get(crate, [])
        )

    changelog_lines = _read_text(repo_root, "debian/changelog").splitlines()
    changelog_first = changelog_lines[0].strip() if changelog_lines else ""
    changelog_match = re.match(r"^safebox \((\d+\.\d+\.\d+)-[^)]+\)", changelog_first)
    versions["debian/changelog"] = changelog_match.group(1) if changelog_match else None

    pkgbuild_text = _read_text(repo_root, "packaging/arch/PKGBUILD")
    pkgver_matches = re.findall(
        r"^pkgver=['\"]?(\d+\.\d+\.\d+)['\"]?$", pkgbuild_text, flags=re.MULTILINE
    )
    versions["packaging/arch/PKGBUILD"] = _single_match_or_none(pkgver_matches)

    snap_text = _read_text(repo_root, "snap/snapcraft.yaml")
    snap_matches = re.findall(
        r"^version:\s*['\"]?(\d+\.\d+\.\d+)['\"]?\s*$", snap_text, flags=re.MULTILINE
    )
    versions["snap/snapcraft.yaml"] = _single_match_or_none(snap_matches)

    for readme in ("README.md", "README.en.md"):
        readme_text = _read_text(repo_root, readme)
        badge_matches = re.findall(r"Release-v(\d+\.\d+\.\d+)", readme_text)
        unique_badges = sorted(set(badge_matches))
        versions[readme] = unique_badges[0] if len(unique_badges) == 1 else None

    state_text = _read_text(repo_root, "usr/share/safebox/safebox_gui_state.py")
    state_matches = re.findall(
        r'^FALLBACK_APP_VERSION\s*=\s*["\'](\d+\.\d+\.\d+)["\']$',
        state_text,
        flags=re.MULTILINE,
    )
    versions["usr/share/safebox/safebox_gui_state.py"] = _single_match_or_none(state_matches)

    return versions


def _collect_auxiliary_checks(repo_root, expected_version, *, require_release_top=False):
    """Validate CHANGELOG.md, README release summaries/links, and packaging details."""
    errors = []

    changelog_md = _read_text(repo_root, "CHANGELOG.md")
    first_heading_match = re.search(r"^(#{1,2}\s+.+)$", changelog_md, flags=re.MULTILINE)
    changelog_headers = CHANGELOG_HEADER_RE.findall(changelog_md)
    if not first_heading_match:
        errors.append("Missing release header (e.g. '# SafeBox vX.Y.Z') in CHANGELOG.md")
    else:
        first_heading = first_heading_match.group(1)
        is_unreleased = bool(re.match(r"^#{1,2}\s+Unreleased\b", first_heading, flags=re.IGNORECASE))
        first_ver_match = CHANGELOG_HEADER_RE.match(first_heading)
        if is_unreleased:
            if require_release_top:
                errors.append(
                    f"CHANGELOG.md top heading must be a versioned release header for a release tag, got {first_heading!r}"
                )
        elif not first_ver_match:
            errors.append(
                f"CHANGELOG.md top heading must be a versioned release header (or '# Unreleased' on main), got {first_heading!r}"
            )
        elif expected_version and first_ver_match.group(1) != expected_version:
            errors.append(
                f"CHANGELOG.md top release header v{first_ver_match.group(1)} does not match manifest version {expected_version!r}"
            )
    if not changelog_headers:
        errors.append("Missing release header (e.g. '# SafeBox vX.Y.Z') in CHANGELOG.md")
    else:
        latest_changelog = changelog_headers[0]
        if expected_version and latest_changelog != expected_version:
            errors.append(
                f"CHANGELOG.md latest release header v{latest_changelog} does not match manifest version {expected_version!r}"
            )
        seen_headers = set()
        for idx, ver in enumerate(changelog_headers):
            if ver in seen_headers:
                errors.append(f"Duplicate CHANGELOG.md release header for v{ver}")
                break
            seen_headers.add(ver)
            if idx > 0 and _semver_tuple(ver) >= _semver_tuple(latest_changelog):
                errors.append(
                    f"CHANGELOG.md header ordering invalid: v{ver} follows latest v{latest_changelog}"
                )
                break

    deb_changelog = _read_text(repo_root, "debian/changelog")
    deb_versions = DEBIAN_STANZA_RE.findall(deb_changelog)
    if deb_versions:
        top_deb = deb_versions[0]
        for older_deb in deb_versions[1:]:
            if _semver_tuple(older_deb) > _semver_tuple(top_deb):
                errors.append(
                    f"debian/changelog top version {top_deb} is older than subsequent entry {older_deb}"
                )
                break

    for readme in ("README.md", "README.en.md"):
        text = _read_text(repo_root, readme)
        summary_versions = re.findall(r"^\*\*v(\d+\.\d+\.\d+):\*\*", text, flags=re.MULTILINE)
        if not summary_versions:
            errors.append(f"Missing release summary highlight (**vX.Y.Z:**) in {readme}")
        elif expected_version and any(ver != expected_version for ver in summary_versions):
            errors.append(
                f"{readme} release summary version mismatch ({summary_versions!r} != {expected_version!r})"
            )

        for pattern in README_INSTALL_REF_PATTERNS:
            ref_versions = pattern.findall(text)
            if expected_version and any(ver != expected_version for ver in ref_versions):
                errors.append(
                    f"{readme} install/release reference mismatch ({ref_versions!r} != {expected_version!r})"
                )

    pkgbuild_text = _read_text(repo_root, "packaging/arch/PKGBUILD")
    for line in pkgbuild_text.splitlines():
        if line.strip().startswith("source="):
            literal_source_vers = re.findall(r"v(\d+\.\d+\.\d+)", line)
            if expected_version and any(ver != expected_version for ver in literal_source_vers):
                errors.append(
                    f"packaging/arch/PKGBUILD source URL contains mismatched version ({literal_source_vers!r} != {expected_version!r})"
                )

    return errors


def check_versions(repo_root, expected_tag=None):
    """Validate that all tracked manifests, changelog headers, and docs share one semver."""
    versions = collect_versions(repo_root)
    missing = [name for name, ver in versions.items() if not ver or not SEMVER_RE.match(ver)]
    unique_versions = sorted({ver for ver in versions.values() if ver})

    errors = []
    if missing:
        errors.append(f"Missing or malformed versions in: {', '.join(missing)}")
    if len(unique_versions) != 1:
        details = ", ".join(f"{name}={ver}" for name, ver in versions.items())
        errors.append(f"Version mismatch across files ({details})")

    normalized_tag = None
    if expected_tag:
        normalized_tag = expected_tag[1:] if expected_tag.startswith("v") else expected_tag
        if not SEMVER_RE.match(normalized_tag):
            errors.append(f"Malformed tag version {expected_tag!r}")
        elif unique_versions and unique_versions != [normalized_tag]:
            errors.append(
                f"Tag version {normalized_tag!r} does not match manifest version {unique_versions[0]!r}"
            )

    target_version = unique_versions[0] if len(unique_versions) == 1 else normalized_tag
    errors.extend(
        _collect_auxiliary_checks(
            repo_root, target_version, require_release_top=bool(expected_tag)
        )
    )

    if errors:
        raise ValueError("; ".join(errors))
    return unique_versions[0], versions


def main(argv=None):
    parser = argparse.ArgumentParser(
        description="Verify SafeBox version consistency across Cargo, packaging, changelog, and README files."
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

    print(
        f"Version consistency check passed: {version} ({len(versions)} manifests + CHANGELOG.md & README release headers)"
    )
    for label, value in versions.items():
        print(f"  - {label}: {value}")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
