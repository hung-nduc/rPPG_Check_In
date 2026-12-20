"""Draws the app icon (a heart with a pulse line) and writes src-tauri/icons/*.png and icon.ico.

Run: uv run --project C:\\Users\\DELL\\envs\\docs python tools/make_icon.py
"""

from pathlib import Path

from PIL import Image, ImageDraw

OUT = Path(__file__).resolve().parent.parent / "src-tauri" / "icons"
S = 1024  # drawn large, then scaled down


def heart(d: ImageDraw.ImageDraw, cx: float, cy: float, r: float, fill) -> None:
    # two circles and a triangle
    d.ellipse([cx - r * 1.0, cy - r * 1.05, cx + 0.02 * r, cy + r * 0.0 - r * 0.05], fill=fill)
    d.ellipse([cx - 0.02 * r, cy - r * 1.05, cx + r * 1.0, cy - r * 0.05], fill=fill)
    d.polygon([(cx - r * 0.94, cy - r * 0.62), (cx + r * 0.94, cy - r * 0.62), (cx, cy + r * 1.1)], fill=fill)
    d.rectangle([cx - r * 0.6, cy - r * 0.9, cx + r * 0.6, cy - r * 0.4], fill=fill)


def draw() -> Image.Image:
    img = Image.new("RGBA", (S, S), (0, 0, 0, 0))
    d = ImageDraw.Draw(img)
    d.rounded_rectangle([40, 40, S - 40, S - 40], radius=210, fill=(24, 36, 56, 255))
    heart(d, S / 2, S * 0.47, S * 0.30, (232, 64, 84, 255))
    # pulse line across the heart
    y = S * 0.52
    pts = [
        (150, y),
        (360, y),
        (430, y - 150),
        (510, y + 190),
        (590, y - 100),
        (640, y),
        (S - 150, y),
    ]
    d.line(pts, fill=(255, 255, 255, 255), width=46, joint="curve")
    for p in (pts[0], pts[-1]):
        d.ellipse([p[0] - 23, p[1] - 23, p[0] + 23, p[1] + 23], fill=(255, 255, 255, 255))
    return img


def main() -> None:
    OUT.mkdir(parents=True, exist_ok=True)
    big = draw()
    for name, size in [("32x32.png", 32), ("128x128.png", 128), ("128x128@2x.png", 256), ("icon.png", 512)]:
        big.resize((size, size), Image.LANCZOS).save(OUT / name)
    big.save(OUT / "icon.ico", sizes=[(16, 16), (24, 24), (32, 32), (48, 48), (64, 64), (128, 128), (256, 256)])
    print("wrote", sorted(p.name for p in OUT.iterdir()))


if __name__ == "__main__":
    main()
