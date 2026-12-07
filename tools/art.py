#!/usr/bin/env python3
"""Draw Encore's art: the banner (Home's tile, encore-tile.png, 624x351)
and the icon (encore-icon.png, 512x512, the mark in white on the app's
colour, as TV OS draws its own apps' icons). An original mark: a disc and
the sound it makes. Needs Pillow, and TV OS's Space Grotesk:

    tools/art.py [path/to/SpaceGrotesk-Variable.ttf]
"""
import sys
from pathlib import Path

from PIL import Image, ImageDraw, ImageFilter, ImageFont

ROOT = Path(__file__).resolve().parent.parent
COLOR = (0xD9, 0x48, 0x0F)
SS = 4  # drawn 4x, scaled down: smooth edges


def mark(draw, cx, cy, r, fill):
    """The disc, its hole, and three arcs of sound to its right."""
    draw.ellipse([cx - r, cy - r, cx + r, cy + r], fill=fill)
    h = r * 0.28
    draw.ellipse([cx - h, cy - h, cx + h, cy + h], fill=(0, 0, 0, 0))
    w = max(int(r * 0.16), 1)
    for i in range(3):
        rr = r * (1.45 + 0.42 * i)
        box = [cx - rr, cy - rr, cx + rr, cy + rr]
        draw.arc(box, -38 + i * 4, 38 - i * 4, fill=fill, width=w)


def layer(size):
    return Image.new("RGBA", (size[0] * SS, size[1] * SS), (0, 0, 0, 0))


def icon():
    size = (512, 512)
    img = Image.new("RGBA", size, COLOR + (255,))
    m = layer(size)
    d = ImageDraw.Draw(m)
    mark(d, 175 * SS, 256 * SS, 100 * SS, (255, 255, 255, 255))
    img.alpha_composite(m.resize(size, Image.LANCZOS))
    img.convert("RGB").save(ROOT / "encore-icon.png", optimize=True)


def tile(font_path):
    size = (624, 351)
    w, h = size
    # A warm gradient, lighter top left, and a soft glow behind the mark.
    img = Image.new("RGB", size)
    px = img.load()
    a, b = (0xF2, 0x6B, 0x2A), (0xA8, 0x2E, 0x08)
    for y in range(h):
        for x in range(w):
            t = min(1.0, (x / w) * 0.6 + (y / h) * 0.4)
            px[x, y] = tuple(int(a[i] * (1 - t) + b[i] * t) for i in range(3))
    glow = Image.new("L", size, 0)
    ImageDraw.Draw(glow).ellipse([20, 70, 260, 290], fill=110)
    glow = glow.filter(ImageFilter.GaussianBlur(40))
    img.paste(Image.new("RGB", size, (255, 190, 140)), (0, 0), glow)
    img = img.convert("RGBA")
    m = layer(size)
    d = ImageDraw.Draw(m)
    mark(d, 118 * SS, 175 * SS, 50 * SS, (255, 255, 255, 255))
    font = ImageFont.truetype(str(font_path), 84 * SS)
    try:
        font.set_variation_by_axes([600])
    except Exception:
        pass
    d.text((272 * SS, 172 * SS), "Encore", font=font, fill=(255, 255, 255, 255), anchor="lm")
    img.alpha_composite(m.resize(size, Image.LANCZOS))
    img.convert("RGB").save(ROOT / "encore-tile.png", optimize=True)


if __name__ == "__main__":
    font = Path(sys.argv[1]) if len(sys.argv) > 1 else ROOT.parent / "tvos/assets/fonts/SpaceGrotesk-Variable.ttf"
    icon()
    tile(font)
