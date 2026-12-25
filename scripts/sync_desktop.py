"""Distribute the shared Rust modules to independently built sibling repositories.

Run from any directory in a Corporis checkout. With --check, report stale snapshots
without writing. Files are formatted using each consumer's rustfmt configuration.
"""
import argparse
from pathlib import Path
import subprocess
import sys

ROOT = Path(__file__).resolve().parents[2]
SOURCE = ROOT / "Cordis/shared/desktop"
CONSUMERS = {
    "window": ["Cerebri/app/src", "Oculi/app/src", "Hepatis/app/src", "Nervi/crates/nervi-macos-surface/src/settings"],
    "group": ["Oculi/crates/oculi-ui/src/settings", "Nervi/crates/nervi-macos-surface/src/settings"],
    "form": ["Hepatis/app/src", "Oculi/crates/oculi-ui/src/settings", "Nervi/crates/nervi-macos-surface/src/settings"],
    "tray": ["Cerebri/app/src", "Oculi/app/src", "Hepatis/app/src"],
}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--check", action="store_true")
    args = parser.parse_args()
    stale = []
    for module, destinations in CONSUMERS.items():
        source = (SOURCE / f"{module}.rs").read_bytes()
        for directory in destinations:
            target = ROOT / directory / f"corporis_{module}.rs"
            formatted = subprocess.run(
                ["rustfmt", "--edition", "2024", "--emit", "stdout"],
                cwd=target.parent, input=source, stdout=subprocess.PIPE, check=True,
            ).stdout
            if target.exists() and target.read_bytes() == formatted:
                continue
            print(target.relative_to(ROOT))
            if args.check:
                stale.append(target)
            else:
                target.write_bytes(formatted)
    return int(bool(stale))


if __name__ == "__main__":
    sys.exit(main())
