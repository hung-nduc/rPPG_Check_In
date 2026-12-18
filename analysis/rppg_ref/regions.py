"""Region masks and colour averages, exactly as docs/PROTOCOL.md sections 6 and 7 say.

The phone (L3), the hub and this reference must agree pixel for pixel, so the polygon fill is
written out here rather than taken from OpenCV: a pixel is inside when its centre
(x + 0.5, y + 0.5) is inside the outline by the even-odd rule.
"""

from __future__ import annotations

import math

import numpy as np

CR_MIN, CR_MAX = 133.0, 173.0
CB_MIN, CB_MAX = 77.0, 127.0
MIN_SKIN_SHARE = 0.30


def polygon_mask(
    points: list[tuple[float, float]], height: int, width: int
) -> np.ndarray:
    """Boolean mask of the pixels whose centre lies inside the polygon (even-odd rule)."""
    mask = np.zeros((height, width), dtype=bool)
    n = len(points)
    if n < 3:
        return mask
    ys = [p[1] for p in points]
    y_lo = max(0, math.floor(min(ys)))
    y_hi = min(height - 1, math.ceil(max(ys)))
    for y in range(y_lo, y_hi + 1):
        yc = y + 0.5
        xs = []
        for i in range(n):
            x1, y1 = points[i]
            x2, y2 = points[(i + 1) % n]
            if (y1 <= yc) != (
                y2 <= yc
            ):  # edge crosses the row centre (half-open, no double count)
                xs.append(x1 + (yc - y1) * (x2 - x1) / (y2 - y1))
        xs.sort()
        for a, b in zip(xs[0::2], xs[1::2], strict=False):
            # pixels with a < x + 0.5 < b, by the half-open rule a <= xc < b
            start = max(0, math.ceil(a - 0.5))
            stop = min(width, math.ceil(b - 0.5))
            if stop > start:
                mask[y, start:stop] = True
    return mask


def skin_mask(rgb: np.ndarray) -> np.ndarray:
    """YCrCb skin rule (Chai and Ngan 1999) on an (..., 3) RGB array of 0-255 values."""
    rgb = rgb.astype(np.float32)
    r, g, b = rgb[..., 0], rgb[..., 1], rgb[..., 2]
    y = 0.299 * r + 0.587 * g + 0.114 * b
    cr = 0.713 * (r - y) + 128.0
    cb = 0.564 * (b - y) + 128.0
    return (cr >= CR_MIN) & (cr <= CR_MAX) & (cb >= CB_MIN) & (cb <= CB_MAX)


def region_means(
    rgb: np.ndarray,
    outlines: list[list[tuple[float, float]]],
    skin: bool = True,
    offset: tuple[int, int] = (0, 0),
) -> list[tuple[float, float, float, int]]:
    """Mean R, G, B and pixel count per region.

    rgb: (H, W, 3) image; outlines: points in full-frame pixels; offset: where rgb's top left
    sits in the full frame (the L2 crop corner). A region with fewer than 30 % skin pixels, or
    none at all, gives (0, 0, 0, 0).
    """
    h, w = rgb.shape[:2]
    ox, oy = offset
    out = []
    for outline in outlines:
        local = [(x - ox, y - oy) for x, y in outline]
        inside = polygon_mask(local, h, w)
        total = int(inside.sum())
        if total == 0:
            out.append((0.0, 0.0, 0.0, 0))
            continue
        pixels = rgb[inside]
        keep = skin_mask(pixels) if skin else np.ones(len(pixels), dtype=bool)
        count = int(keep.sum())
        if count == 0 or count < MIN_SKIN_SHARE * total:
            out.append((0.0, 0.0, 0.0, 0))
            continue
        mean = pixels[keep].astype(np.float64).mean(axis=0)
        out.append((float(mean[0]), float(mean[1]), float(mean[2]), count))
    return out


def split_outlines(
    points: list[tuple[int, int]], sizes: list[int]
) -> list[list[tuple[float, float]]]:
    """Cut the flat point list of a frame message into one outline per region."""
    outlines, i = [], 0
    for size in sizes:
        outlines.append([(float(x), float(y)) for x, y in points[i : i + size]])
        i += size
    return outlines
