#!/usr/bin/env python3
"""Draws the pictures in README.md again, from the app itself.

    python3 scripts/readme_media.py            # needs Pillow (pip install pillow)

Runs `./scripts/cordis.sh --snapshot` into a temporary folder: sample hosts,
sample sessions, no window, nothing of yours. Then writes docs/media/: the
workspace, its light and dark GIF, tmux, Files, a new host, the iPhone app,
and a GIF of the four themes.
"""

import subprocess
import sys
import tempfile
from pathlib import Path

from PIL import Image

ROOT = Path(__file__).resolve().parent.parent
MEDIA = ROOT / "docs" / "media"
WIDTH = 1600


def fit(image: Image.Image, width: int = WIDTH) -> Image.Image:
    image = image.convert("RGB")
    if image.width <= width:
        return image
    return image.resize((width, round(image.height * width / image.width)), Image.LANCZOS)


def gif(frames: list[Image.Image], out: Path, ms: int, width: int) -> None:
    frames = [fit(f, width) for f in frames]
    frames[0].save(out, save_all=True, append_images=frames[1:], duration=ms, loop=0, optimize=True)


def side_by_side(images: list[Image.Image], gap: int = 48) -> Image.Image:
    height = max(i.height for i in images)
    width = sum(i.width for i in images) + gap * (len(images) - 1)
    canvas = Image.new("RGBA", (width, height), (0, 0, 0, 0))
    x = 0
    for image in images:
        canvas.paste(image, (x, 0), image if image.mode == "RGBA" else None)
        x += image.width + gap
    return canvas


def main() -> int:
    MEDIA.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory() as tmp:
        subprocess.run([str(ROOT / "scripts" / "cordis.sh"), "--snapshot", tmp], check=True)
        drawn = Path(tmp)
        shot = lambda name: Image.open(drawn / f"{name}.png")
        fit(shot("workspace-hero-dark")).save(MEDIA / "workspace.png", optimize=True)
        gif([shot("workspace-hero-dark"), shot("workspace-hero-light")], MEDIA / "workspace.gif", 1800, 1200)
        fit(shot("tmux-menu-dark")).save(MEDIA / "tmux.png", optimize=True)
        fit(shot("files-panel-light")).save(MEDIA / "files.png", optimize=True)
        fit(shot("new-host"), 1200).save(MEDIA / "new-host.png", optimize=True)
        phone = side_by_side([shot("phone-hosts").convert("RGBA"), shot("phone-plugin-tmux-dark").convert("RGBA")])
        phone.resize((phone.width // 2, phone.height // 2), Image.LANCZOS).save(MEDIA / "iphone.png", optimize=True)
        themes = ["classic-dark", "frosted-dark", "soft-dark", "soft-light", "classic-light"]
        gif([shot(f"theme-{t}-settings") for t in themes], MEDIA / "themes.gif", 1300, 1000)
    print(f"README pictures in {MEDIA.relative_to(ROOT)}")
    return 0


if __name__ == "__main__":
    sys.exit(main())
