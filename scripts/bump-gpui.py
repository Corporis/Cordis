#!/usr/bin/env python3
"""Move GPUI to Zed's latest stable release (Decisions/0022).

GPUI comes from its own repository, at the commit that Zed's manifest names
in that release: the workspace manifest holds it once each for `gpui`,
`gpui_platform`, `gpui_ios` and `gpui_wgpu`, and says which Zed it is. This
finds Zed's latest stable release, moves the commit and the version to it
and updates the lockfile.

`--check` changes nothing and fails when a newer release is out. The
`gpui-release` gate job runs that nightly.
"""

from __future__ import annotations

import argparse
import json
import os
import re
import subprocess
import sys
import urllib.request
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
MANIFEST = ROOT / "Cargo.toml"
RELEASES = "https://api.github.com/repos/zed-industries/zed/releases/latest"
ZED_MANIFEST = "https://raw.githubusercontent.com/zed-industries/zed/{tag}/Cargo.toml"
# `gpui = { git = "https://github.com/zed-industries/gpui", rev = "7272…", ... }`
PINNED = re.compile(
    r'^(gpui(?:_platform|_ios|_wgpu)? = \{ git = "https://github\.com/zed-industries/gpui", rev = ")'
    r'([0-9a-f]{40})(")',
    re.MULTILINE,
)
# In the comment over them: `# (Decisions/0022): Zed v1.33.0.`
RELEASE = re.compile(r"^(# .*\bZed )(v\d+\.\d+\.\d+)\b", re.MULTILINE)
STABLE = re.compile(r"v\d+\.\d+\.\d+")
COMMIT = re.compile(r"[0-9a-f]{40}")


def revision(manifest: str) -> str:
    """The one GPUI commit a manifest names: this workspace's, or Zed's own."""
    revisions = {found.group(2) for found in PINNED.finditer(manifest)}
    if len(revisions) != 1:
        raise RuntimeError("The manifest must name GPUI at one commit")
    return revisions.pop()


def pinned(manifest: str) -> str:
    """The Zed release this workspace's GPUI is from."""
    revision(manifest)
    releases = RELEASE.findall(manifest)
    if len(PINNED.findall(manifest)) != 4 or len(releases) != 1:
        raise RuntimeError(
            "Cargo.toml must name gpui, gpui_platform, gpui_ios and gpui_wgpu, and one Zed release over them"
        )
    return releases[0][1]


def moved(manifest: str, tag: str, commit: str) -> str:
    if not STABLE.fullmatch(tag):
        raise RuntimeError(f"{tag!r} is not a stable Zed release tag")
    if not COMMIT.fullmatch(commit):
        raise RuntimeError(f"{commit!r} is not a commit")
    manifest = RELEASE.sub(lambda found: f"{found.group(1)}{tag}", manifest)
    return PINNED.sub(lambda found: f"{found.group(1)}{commit}{found.group(3)}", manifest)


def version(tag: str) -> tuple[int, ...]:
    return tuple(int(part) for part in tag.removeprefix("v").split("."))


def latest() -> str:
    """Zed's latest stable release. `/releases/latest` skips pre-releases."""
    request = urllib.request.Request(RELEASES, headers={"Accept": "application/vnd.github+json"})
    token = os.environ.get("GITHUB_TOKEN")
    if token:
        request.add_header("Authorization", f"Bearer {token}")
    with urllib.request.urlopen(request, timeout=30) as response:
        tag = json.load(response).get("tag_name", "")
    if not STABLE.fullmatch(tag):
        raise RuntimeError(f"Zed's latest release has tag {tag!r}, not a stable version")
    return tag


def built_with(tag: str) -> str:
    """The GPUI commit that Zed release is built with."""
    with urllib.request.urlopen(ZED_MANIFEST.format(tag=tag), timeout=30) as response:
        return revision(response.read().decode("utf-8"))


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--check", action="store_true", help="fail when a newer release is out")
    args = parser.parse_args()
    manifest = MANIFEST.read_text(encoding="utf-8")
    current, newest = pinned(manifest), latest()
    if version(newest) <= version(current):
        print(f"GPUI is at Zed {current}, the latest stable release.")
        return 0
    if args.check:
        print(f"Zed {newest} is out; GPUI is at {current}. Run scripts/bump-gpui.py.", file=sys.stderr)
        return 1
    MANIFEST.write_text(moved(manifest, newest, built_with(newest)), encoding="utf-8")
    subprocess.run(["cargo", "update", "-p", "gpui"], cwd=ROOT, check=True)
    print(f"GPUI moved from Zed {current} to {newest}.")
    return 0


if __name__ == "__main__":
    sys.exit(main())
