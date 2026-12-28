"""Turn the three-up icon sheet into menu bar template icons.

Usage: python3 scripts/make_icons.py <sheet.jpeg>

Writes assets/icon-{asleep,armed,working}.png for previewing and .rgba (raw
RGBA, all the same size) for the binary to embed. The asleep icon keeps only
the outline, no face. The armed icon is also
written filled (solid shape, face knocked out, slightly larger) as
icon-armed-filled, since it is the one meant to catch the eye. Black ink becomes opaque,
white becomes transparent; macOS recolours template icons for light and dark
menu bars.
"""

import sys
from pathlib import Path

from collections import deque

from PIL import Image, ImageFilter

NAMES = ["asleep", "armed", "working"]
SIZE = 64  # px, square; macOS draws status items 18pt tall and scales this down.
# Share of the 18pt slot the glyph fills. 0.75 puts it at about 13.5pt, the
# visual size of system icons such as the microphone.
GLYPH_FRACTION = 0.75
FILLED_GLYPH_FRACTION = 0.9
INK = 128  # luminance below this counts as ink when finding each icon's box.
MIN_INK_PIXELS = 50  # ignore specks such as JPEG noise or a stray dot.

sheet = Image.open(sys.argv[1]).convert("L")
w, h = sheet.size
px = sheet.load()
out = Path(__file__).resolve().parent.parent / "assets"


def bbox(x0: int, x1: int) -> tuple[int, int, int, int]:
    """Bounding box of ink columns/rows within [x0, x1), skipping sparse ones."""
    cols = [x for x in range(x0, x1) if sum(px[x, y] < INK for y in range(h)) > 2]
    rows = [y for y in range(h) if sum(px[x, y] < INK for x in range(x0, x1)) > 2]
    return min(cols), min(rows), max(cols) + 1, max(rows) + 1


# Split the sheet into thirds; trim a margin so edge specks are excluded.
third = w // 3
boxes = [bbox(i * third + 15, (i + 1) * third - 15) for i in range(3)]
# One square crop size for all three, with padding so the glyph fills
# GLYPH_FRACTION of the final icon.
glyph = max(max(b[2] - b[0], b[3] - b[1]) for b in boxes)
crop_w = crop_h = round(glyph / GLYPH_FRACTION)




def flood(mask: list[list[bool]], start: tuple[int, int]) -> set[tuple[int, int]]:
    """4-connected pixels reachable from start through True cells."""
    rows, cols = len(mask), len(mask[0])
    seen, todo = {start}, deque([start])
    while todo:
        y, x = todo.popleft()
        for ny, nx in ((y + 1, x), (y - 1, x), (y, x + 1), (y, x - 1)):
            if 0 <= ny < rows and 0 <= nx < cols and mask[ny][nx] and (ny, nx) not in seen:
                seen.add((ny, nx))
                todo.append((ny, nx))
    return seen


def filled(region: Image.Image) -> Image.Image:
    """Fill the outline solid and knock the face out of it, at full resolution."""
    gw, gh = region.size
    rp = region.load()
    ink = [[rp[x, y] < INK for x in range(gw)] for y in range(gh)]
    outside = flood([[not v for v in row] for row in ink], (0, 0))
    # Ink components: the biggest is the outline, the rest is the face.
    unseen = {(y, x) for y in range(gh) for x in range(gw) if ink[y][x]}
    parts = []
    while unseen:
        part = flood(ink, next(iter(unseen)))
        unseen -= part
        parts.append(part)
    outline = max(parts, key=len)
    # Face ink only, with its anti-aliased fringe, then thickened so the
    # knocked-out features still read at menu bar size.
    face_core = Image.new("L", region.size, 0)
    for part in parts:
        if part is not outline:
            for y, x in part:
                face_core.putpixel((x, y), 255)
    fringe = face_core.filter(ImageFilter.MaxFilter(5)).load()
    face = Image.new("L", region.size, 0)
    fp = face.load()
    for y in range(gh):
        for x in range(gw):
            if fringe[x, y]:
                fp[x, y] = 255 - rp[x, y]
    face = face.filter(ImageFilter.MaxFilter(9)).filter(ImageFilter.GaussianBlur(1)).load()
    alpha = Image.new("L", region.size, 0)
    ap = alpha.load()
    for y in range(gh):
        for x in range(gw):
            a = 255 - rp[x, y]
            if (y, x) in outside:
                ap[x, y] = a
            else:
                ap[x, y] = 255 - face[x, y]
    return alpha


def outline_only(region: Image.Image) -> Image.Image:
    """Paint every ink component except the largest (the outline) white."""
    gw, gh = region.size
    rp = region.load()
    ink = [[rp[x, y] < INK for x in range(gw)] for y in range(gh)]
    unseen = {(y, x) for y in range(gh) for x in range(gw) if ink[y][x]}
    parts = []
    while unseen:
        part = flood(ink, next(iter(unseen)))
        unseen -= part
        parts.append(part)
    outline = max(parts, key=len)
    face = Image.new("L", region.size, 0)
    for part in parts:
        if part is not outline:
            for y, x in part:
                face.putpixel((x, y), 255)
    # Grow the mask so the anti-aliased fringe of each feature goes too.
    face = face.filter(ImageFilter.MaxFilter(5))
    cleaned = region.copy()
    cleaned.paste(255, mask=face)
    return cleaned


for name, (x0, y0, x1, y1) in zip(NAMES, boxes):
    # Centre each crop in a common canvas so all three share one size.
    cx, cy = (x0 + x1) // 2, (y0 + y1) // 2
    region = sheet.crop((cx - crop_w // 2, cy - crop_h // 2, cx - crop_w // 2 + crop_w, cy - crop_h // 2 + crop_h))
    if name == "asleep":
        region = outline_only(region)
    alpha = region.point(lambda v: 255 - v).resize((SIZE, SIZE), Image.LANCZOS)
    icon = Image.new("RGBA", alpha.size, (0, 0, 0, 0))
    icon.putalpha(alpha)
    icon.save(out / f"icon-{name}.png")
    (out / f"icon-{name}.rgba").write_bytes(icon.tobytes())

x0, y0, x1, y1 = boxes[NAMES.index("armed")]
cx, cy = (x0 + x1) // 2, (y0 + y1) // 2
side = round(max(x1 - x0, y1 - y0) / FILLED_GLYPH_FRACTION)
region = sheet.crop((cx - side // 2, cy - side // 2, cx - side // 2 + side, cy - side // 2 + side))
alpha = filled(region).resize((SIZE, SIZE), Image.LANCZOS)
icon = Image.new("RGBA", alpha.size, (0, 0, 0, 0))
icon.putalpha(alpha)
icon.save(out / "icon-armed-filled.png")
(out / "icon-armed-filled.rgba").write_bytes(icon.tobytes())

print(f"{SIZE}x{SIZE}")
