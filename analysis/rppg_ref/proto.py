"""Frame messages, version 1: pack and parse exactly as docs/PROTOCOL.md section 3 says."""

from __future__ import annotations

import json
import struct
from dataclasses import dataclass, field
from pathlib import Path

MAGIC = b"RP"
VERSION = 1
HEADER = struct.Struct("<2sBBIqqqHHBBH")  # up to and including n_points: 40 bytes
assert HEADER.size == 40
FLAG_FACE = 0x01
FLAG_LOCKED = 0x02  # proposed in PROTOCOL.md, open question 1
L3_REGION = struct.Struct("<fffI")  # mean R, G, B, pixel count
L3_PAYLOAD_SIZE = 3 * L3_REGION.size  # 48

REPO = Path(__file__).resolve().parents[2]
REGIONS_FILE = REPO / "docs" / "regions.json"


class ProtocolError(ValueError):
    """A message that does not follow the protocol."""


@dataclass
class Frame:
    level: int
    seq: int
    t0_capture_ns: int
    t1_points_ns: int
    t2_send_ns: int
    width: int
    height: int
    jpeg_quality: int
    flags: int
    points: list[tuple[int, int]] = field(default_factory=list)
    crop_x: int = 0
    crop_y: int = 0
    payload: bytes = b""
    version: int = VERSION

    @property
    def face(self) -> bool:
        return bool(self.flags & FLAG_FACE)

    def l3_means(self) -> list[tuple[float, float, float, int]]:
        """The three (R, G, B, pixel count) tuples of an L3 payload."""
        if self.level != 3 or len(self.payload) != L3_PAYLOAD_SIZE:
            raise ProtocolError("not an L3 payload")
        return [
            L3_REGION.unpack_from(self.payload, i * L3_REGION.size) for i in range(3)
        ]


def pack(frame: Frame) -> bytes:
    """Build the binary message for one frame."""
    if frame.level not in (1, 2, 3):
        raise ProtocolError(f"level {frame.level}")
    head = HEADER.pack(
        MAGIC,
        frame.version,
        frame.level,
        frame.seq,
        frame.t0_capture_ns,
        frame.t1_points_ns,
        frame.t2_send_ns,
        frame.width,
        frame.height,
        frame.jpeg_quality,
        frame.flags,
        len(frame.points),
    )
    pts = b"".join(struct.pack("<HH", x, y) for x, y in frame.points)
    return head + pts + struct.pack("<HH", frame.crop_x, frame.crop_y) + frame.payload


def parse(message: bytes) -> Frame:
    """Read one binary message; raises ProtocolError for anything malformed."""
    if len(message) < HEADER.size + 4:
        raise ProtocolError(f"too short: {len(message)} bytes")
    magic, version, level, seq, t0, t1, t2, w, h, q, flags, n = HEADER.unpack_from(
        message
    )
    if magic != MAGIC:
        raise ProtocolError(f"bad magic {magic!r}")
    if version != VERSION:
        raise ProtocolError(f"version {version}")
    if level not in (1, 2, 3):
        raise ProtocolError(f"level {level}")
    end = HEADER.size + 4 * n
    if len(message) < end + 4:
        raise ProtocolError(f"too short for {n} points: {len(message)} bytes")
    points = [struct.unpack_from("<HH", message, HEADER.size + 4 * i) for i in range(n)]
    crop_x, crop_y = struct.unpack_from("<HH", message, end)
    return Frame(
        level,
        seq,
        t0,
        t1,
        t2,
        w,
        h,
        q,
        flags,
        points,
        crop_x,
        crop_y,
        message[end + 4 :],
        version,
    )


def load_regions(path: Path = REGIONS_FILE) -> list[tuple[str, list[int]]]:
    """The region outlines from docs/regions.json, as (name, MediaPipe point numbers)."""
    data = json.loads(path.read_text(encoding="utf-8"))
    return [(r["name"], list(r["points"])) for r in data["regions"]]


def region_point_ids(path: Path = REGIONS_FILE) -> list[int]:
    """All outline point numbers in message order (30 for version 1)."""
    return [i for _, ids in load_regions(path) for i in ids]
