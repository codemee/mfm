# /// script
# requires-python = ">=3.10"
# dependencies = ["pillow"]
# ///
"""產生 mfm 的應用程式圖示：資料夾，右下角疊一個「田」字形的分割窗格。

用法（在專案根目錄）：
    uv run assets/make_icon.py            # 產生 assets/icon.png、icon.ico、icon-24/32/48.png
    uv run assets/make_icon.py 預覽.png    # 另外輸出各尺寸的預覽圖（淺色與深色底各一排）

規格與 FEditor 的圖示一致：透明背景；每個尺寸都以 8 倍解析度繪製再縮小；
16～32 px 使用較粗線條的簡化版。
"""

import io
import struct
import sys
from pathlib import Path

from PIL import Image, ImageDraw, ImageFilter

SUPERSAMPLE = 8
SIZES = [16, 24, 32, 48, 64, 128, 256]
OUT_DIR = Path(__file__).parent

OUTLINE = (0xB0, 0x6A, 0x00, 255)  # 資料夾外框
BACK = (0xE8, 0x98, 0x0C, 255)  # 資料夾背板
FRONT_TOP = (0xFF, 0xDA, 0x6A, 255)
FRONT_BOTTOM = (0xFB, 0xB8, 0x24, 255)
NAVY = (0x14, 0x2F, 0x86, 255)  # 窗格外框（和 FEditor 相同）
BLUE = (0x3B, 0x6F, 0xE0, 255)  # 作用中的窗格
PANE = (0xEE, 0xF3, 0xFF, 255)


def render(size: int) -> Image.Image:
    S = size * SUPERSAMPLE
    small = size <= 32

    def P(x: float, y: float) -> tuple[float, float]:
        return (x * S, y * S)

    def box(x0, y0, x1, y1):
        return [P(x0, y0), P(x1, y1)]

    def layer(draw_fn) -> Image.Image:
        im = Image.new("RGBA", (S, S), (0, 0, 0, 0))
        draw_fn(ImageDraw.Draw(im))
        return im

    def shadow(x0, y0, x1, y1, radius, alpha) -> Image.Image:
        im = layer(lambda d: d.rounded_rectangle(
            box(x0 + 0.014, y0 + 0.022, x1 + 0.014, y1 + 0.022), radius=radius * S, fill=(40, 30, 0, alpha)))
        return im.filter(ImageFilter.GaussianBlur(radius=0.008 * S))

    img = Image.new("RGBA", (S, S), (0, 0, 0, 0))
    border = 0.05 if small else 0.022

    # ── 資料夾 ──────────────────────────────────────────────
    img = Image.alpha_composite(img, shadow(0.04, 0.17, 0.88, 0.82, 0.07, 100))

    def back(d):
        # 背板和左上角的分頁耳朵
        d.rounded_rectangle(box(0.04, 0.09, 0.42, 0.34), radius=0.06 * S, fill=OUTLINE)
        d.rounded_rectangle(box(0.04, 0.17, 0.88, 0.82), radius=0.07 * S, fill=OUTLINE)
        d.rounded_rectangle(box(0.04 + border, 0.09 + border, 0.42 - border, 0.34),
                            radius=(0.06 - border) * S, fill=BACK)
        d.rounded_rectangle(box(0.04 + border, 0.17 + border, 0.88 - border, 0.82 - border),
                            radius=(0.07 - border) * S, fill=BACK)

    img = Image.alpha_composite(img, layer(back))

    # 前蓋：上淺下深的漸層
    y0, y1 = 0.30, 0.82
    gradient = Image.new("RGBA", (S, S), (0, 0, 0, 0))
    gd = ImageDraw.Draw(gradient)
    for row in range(int(y0 * S), int(y1 * S) + 1):
        t = (row / S - y0) / (y1 - y0)
        color = tuple(round(a + (b - a) * t) for a, b in zip(FRONT_TOP, FRONT_BOTTOM))
        gd.line([(0, row), (S, row)], fill=color)
    mask = Image.new("L", (S, S), 0)
    ImageDraw.Draw(mask).rounded_rectangle(
        box(0.04 + border, y0 + border, 0.88 - border, y1 - border), radius=(0.06 - border) * S, fill=255)
    img = Image.alpha_composite(img, layer(
        lambda d: d.rounded_rectangle(box(0.04, y0, 0.88, y1), radius=0.06 * S, fill=OUTLINE)))
    img.paste(gradient, (0, 0), mask)

    # ── 「田」字形窗格（右下角，蓋在資料夾上）──────────────
    x0, y0, x1, y1 = (0.40, 0.42, 0.98, 0.98) if small else (0.44, 0.45, 0.97, 0.95)
    radius = 0.08
    img = Image.alpha_composite(img, shadow(x0, y0, x1, y1, radius, 130))
    frame = 0.075 if small else 0.042
    gap = 0.06 if small else 0.032

    def panes(d):
        d.rounded_rectangle(box(x0, y0, x1, y1), radius=radius * S, fill=NAVY)
        w = (x1 - x0 - 2 * frame - gap) / 2
        h = (y1 - y0 - 2 * frame - gap) / 2
        for row in range(2):
            for column in range(2):
                left = x0 + frame + column * (w + gap)
                top = y0 + frame + row * (h + gap)
                fill = BLUE if (row, column) == (0, 0) else PANE
                d.rounded_rectangle(box(left, top, left + w, top + h), radius=0.02 * S, fill=fill)

    img = Image.alpha_composite(img, layer(panes))
    return img.resize((size, size), Image.LANCZOS)


def write_ico(path: Path, images: list[tuple[int, bytes]]) -> None:
    """寫出 ICO：每個尺寸內嵌一張 PNG。"""
    header = struct.pack("<HHH", 0, 1, len(images))
    offset = 6 + 16 * len(images)
    entries, data = b"", b""
    for size, png in images:
        dim = 0 if size >= 256 else size  # 0 代表 256
        entries += struct.pack("<BBBBHHII", dim, dim, 0, 0, 1, 32, len(png), offset + len(data))
        data += png
    path.write_bytes(header + entries + data)


def main() -> None:
    rendered = {s: render(s) for s in SIZES}
    rendered[256].save(OUT_DIR / "icon.png")
    for s in (24, 32, 48):
        rendered[s].save(OUT_DIR / f"icon-{s}.png")
    pngs = []
    for s in SIZES:
        buf = io.BytesIO()
        rendered[s].save(buf, format="PNG")
        pngs.append((s, buf.getvalue()))
    write_ico(OUT_DIR / "icon.ico", pngs)

    if len(sys.argv) > 1:
        width = 256 + 40 + 4 * (16 + 24 + 32 + 48) + 90
        sheet = Image.new("RGBA", (width, 600), (255, 255, 255, 255))
        sheet.paste(Image.new("RGBA", (width, 300), (32, 32, 36, 255)), (0, 300))
        for y0 in (0, 300):
            sheet.alpha_composite(rendered[256], (10, y0 + 22))
            x = 256 + 40
            for s in (48, 32, 24, 16):
                sheet.alpha_composite(rendered[s].resize((s * 4, s * 4), Image.NEAREST), (x, y0 + 22))
                sheet.alpha_composite(rendered[s], (x, y0 + 22 + s * 4 + 12))
                x += s * 4 + 10
        sheet.save(sys.argv[1])


if __name__ == "__main__":
    main()
