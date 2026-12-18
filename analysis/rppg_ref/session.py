"""Reading a session folder the hub wrote (frames.bin, frames_meta.csv, ref_ppg.csv, events.csv)."""

from __future__ import annotations

import struct
from collections.abc import Iterator
from pathlib import Path

import cv2
import numpy as np
import pandas as pd

from . import proto, regions


def iter_frames(path: Path) -> Iterator[bytes]:
    """Messages from frames.bin: each is a u32 little-endian length, then the message."""
    with path.open("rb") as f:
        while head := f.read(4):
            if len(head) < 4:
                raise ValueError(f"{path}: truncated length")
            (n,) = struct.unpack("<I", head)
            msg = f.read(n)
            if len(msg) < n:
                raise ValueError(f"{path}: truncated message")
            yield msg


def frame_means(
    frame: proto.Frame, sizes: list[int]
) -> list[tuple[float, float, float, int]] | None:
    """The three region averages of one frame, from its JPEG or its L3 payload; None without a face."""
    if not frame.face:
        return None
    if frame.level == 3:
        return [tuple(m) for m in frame.l3_means()]
    bgr = cv2.imdecode(np.frombuffer(frame.payload, np.uint8), cv2.IMREAD_COLOR)
    if bgr is None:
        return None
    rgb = cv2.cvtColor(bgr, cv2.COLOR_BGR2RGB)
    outlines = regions.split_outlines(frame.points, sizes)
    offset = (frame.crop_x, frame.crop_y) if frame.level == 2 else (0, 0)
    return regions.region_means(rgb, outlines, offset=offset)


def load_means(session: Path, cache: bool = True) -> pd.DataFrame:
    """One row per frame: seq, t0 on the hub clock (ns) and R, G, B, count per region.

    The hub clock time comes from frames_meta.csv (t0 + the offset from the phone's pings); a
    frame without an offset yet uses the phone's own t0. Cached in means.csv next to frames.bin.
    """
    out = session / "means.csv"
    if (
        cache
        and out.exists()
        and out.stat().st_mtime >= (session / "frames.bin").stat().st_mtime
    ):
        return pd.read_csv(out)
    names = [n for n, _ in proto.load_regions()]
    sizes = [len(ids) for _, ids in proto.load_regions()]
    meta = pd.read_csv(session / "frames_meta.csv")
    rows = []
    for i, msg in enumerate(iter_frames(session / "frames.bin")):
        f = proto.parse(msg)
        t_hub = meta["t0_hub_ns"].iloc[i] if i < len(meta) else np.nan
        row: dict[str, object] = {
            "seq": f.seq,
            "t0_ns": int(t_hub) if pd.notna(t_hub) else f.t0_capture_ns,
            "level": f.level,
        }
        m = frame_means(f, sizes)
        for name, vals in zip(
            names, m or [(np.nan, np.nan, np.nan, 0)] * len(names), strict=True
        ):
            r, g, b, c = vals
            ok = c > 0
            row |= {f"{name}_r": r if ok else np.nan, f"{name}_g": g if ok else np.nan}
            row |= {f"{name}_b": b if ok else np.nan, f"{name}_n": c}
        rows.append(row)
    df = pd.DataFrame(rows)
    if cache:
        df.to_csv(out, index=False)
    return df


def means_by_region(df: pd.DataFrame) -> tuple[np.ndarray, dict[str, np.ndarray]]:
    """(t0 ns, {region: (N, 3) R, G, B}) in capture order, ready for chain.run."""
    df = df.sort_values("t0_ns")
    names = [n for n, _ in proto.load_regions()]
    return df["t0_ns"].to_numpy(np.int64), {
        n: df[[f"{n}_r", f"{n}_g", f"{n}_b"]].to_numpy(float) for n in names
    }


def load_events(session: Path) -> pd.DataFrame:
    return pd.read_csv(session / "events.csv", keep_default_na=False)


def conditions(events: pd.DataFrame) -> list[tuple[int, int, str]]:
    """(from ms, to ms, condition) spans from the session's condition events."""
    marks = events[events["kind"].isin(["condition", "stop"])]
    spans = []
    rows = list(marks.itertuples())
    for a, b in zip(rows, [*rows[1:], None], strict=True):
        if a.kind != "condition":
            continue
        end = b.t_ms if b is not None else np.iinfo(np.int64).max
        spans.append((int(a.t_ms), int(end), str(a.text)))
    return spans


def condition_at(spans: list[tuple[int, int, str]], t_ms: int) -> str:
    for a, b, name in spans:
        if a <= t_ms < b:
            return name
    return ""
