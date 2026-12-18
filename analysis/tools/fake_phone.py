"""Fake phone: sends frame messages to the hub exactly as the phone app will (docs/PROTOCOL.md).

Uses:
  uv run python tools/fake_phone.py --write-vectors            # test-vectors/l1..l3 (.bin + .json)
  uv run python tools/fake_phone.py --synthetic                # made-up face with a 72 bpm pulse
  uv run python tools/fake_phone.py --source 0                 # laptop webcam, MediaPipe face points
  uv run python tools/fake_phone.py --source clip.mp4 --level 3 --hub ws://192.168.88.253:8080/ingest

It is also the Gate 1 fallback: with --source pointing at the IP Webcam app's stream, it plays
the phone's part with the same messages.
"""

from __future__ import annotations

import argparse
import contextlib
import hashlib
import json
import math
import sys
import threading
import time
import urllib.request
from pathlib import Path

import cv2
import numpy as np

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))

from rppg_ref import proto, regions

ANALYSIS = Path(__file__).resolve().parents[1]
REPO = ANALYSIS.parent
VECTORS = REPO / "test-vectors"
MODEL = ANALYSIS / "models" / "face_landmarker.task"
MODEL_URL = (
    "https://storage.googleapis.com/mediapipe-models/face_landmarker/face_landmarker/float16/latest/"
    "face_landmarker.task"
)
L2_MARGIN = 8
PING_EVERY_S = 5.0

# Canonical face model positions (x right, y up, arbitrary units) of the region points, used to
# draw the synthetic face; taken from MediaPipe's canonical_face_model.obj.
CANONICAL = {
    109: (-1.89, 8.24), 10: (0.0, 8.26), 338: (1.89, 8.24), 297: (3.52, 8.01), 299: (3.06, 6.57),
    337: (1.62, 6.6), 151: (0.0, 6.55), 108: (-1.62, 6.6), 69: (-3.06, 6.57), 67: (-3.52, 8.01),
    117: (-5.26, 0.95), 118: (-4.43, 0.72), 119: (-3.3, 0.86), 100: (-2.34, 0.57), 142: (-2.1, -0.16),
    203: (-2.31, -1.57), 206: (-2.96, -2.27), 207: (-4.39, -2.68), 187: (-5.28, -2.24), 123: (-6.34, -0.53),
    346: (5.26, 0.95), 347: (4.43, 0.72), 348: (3.3, 0.86), 329: (2.34, 0.57), 371: (2.1, -0.16),
    423: (2.31, -1.57), 426: (2.96, -2.27), 427: (4.39, -2.68), 411: (5.28, -2.24), 352: (6.34, -0.53),
}  # fmt: skip


# ---------------------------------------------------------------- sources


class SyntheticSource:
    """A skin-coloured face whose colour pulses at a set heart rate, with exact face points."""

    def __init__(
        self, width: int = 640, height: int = 480, bpm: float = 72.0, seed: int = 1
    ) -> None:
        self.w, self.h, self.bpm = width, height, bpm
        self.rng = np.random.default_rng(seed)
        self.ids = proto.region_point_ids()
        scale = height / 26.0
        cx, cy = width / 2, height / 2 + 1.0 * scale
        self.points = [
            (round(cx + CANONICAL[i][0] * scale), round(cy - CANONICAL[i][1] * scale))
            for i in self.ids
        ]
        self.base = np.zeros((height, width, 3), np.float32)
        self.base[:] = (70, 80, 90)  # background
        face = np.zeros((height, width), np.uint8)
        cv2.ellipse(
            face,
            (int(cx), int(cy)),
            (int(7.6 * scale), int(9.6 * scale)),
            0,
            0,
            360,
            255,
            -1,
        )
        self.face = face > 0
        self.base[self.face] = (196, 140, 118)  # skin, inside the YCrCb rule

    def read(self, t_s: float) -> tuple[np.ndarray, list[tuple[int, int]] | None]:
        img = self.base.copy()
        pulse = math.sin(2 * math.pi * self.bpm / 60.0 * t_s)
        img[self.face] *= np.array(
            [1 + 0.002 * pulse, 1 + 0.006 * pulse, 1 + 0.002 * pulse], np.float32
        )
        img += self.rng.normal(0, 1.5, img.shape).astype(np.float32)
        return np.clip(img, 0, 255).astype(np.uint8), self.points


class CameraSource:
    """A webcam index, video file or stream URL, with MediaPipe Face Landmarker for the points."""

    def __init__(self, source: str, width: int, height: int) -> None:
        self.cap = cv2.VideoCapture(int(source) if source.isdigit() else source)
        if source.isdigit():
            self.cap.set(cv2.CAP_PROP_FRAME_WIDTH, width)
            self.cap.set(cv2.CAP_PROP_FRAME_HEIGHT, height)
        if not self.cap.isOpened():
            raise SystemExit(f"cannot open video source {source}")
        self.ids = proto.region_point_ids()
        self.landmarker = _landmarker()
        self.last_ms = -1

    def read(
        self, t_s: float
    ) -> tuple[np.ndarray, list[tuple[int, int]] | None] | None:
        ok, bgr = self.cap.read()
        if not ok:
            return None
        rgb = cv2.cvtColor(bgr, cv2.COLOR_BGR2RGB)
        import mediapipe as mp

        ms = max(self.last_ms + 1, int(t_s * 1000))
        self.last_ms = ms
        result = self.landmarker.detect_for_video(
            mp.Image(image_format=mp.ImageFormat.SRGB, data=rgb), ms
        )
        if not result.face_landmarks:
            return rgb, None
        lm = result.face_landmarks[0]
        h, w = rgb.shape[:2]
        pts = [
            (_clip(round(lm[i].x * w), w), _clip(round(lm[i].y * h), h))
            for i in self.ids
        ]
        return rgb, pts


def _clip(v: int, n: int) -> int:
    return min(max(v, 0), n - 1)


def _landmarker():
    import mediapipe as mp
    from mediapipe.tasks.python import BaseOptions, vision

    if not MODEL.exists():
        MODEL.parent.mkdir(parents=True, exist_ok=True)
        print(f"downloading {MODEL_URL}")
        urllib.request.urlretrieve(MODEL_URL, MODEL)
    options = vision.FaceLandmarkerOptions(
        base_options=BaseOptions(model_asset_path=str(MODEL)),
        running_mode=vision.RunningMode.VIDEO,
        num_faces=1,
    )
    del mp
    return vision.FaceLandmarker.create_from_options(options)


# ---------------------------------------------------------------- packing


def jpeg(rgb: np.ndarray, quality: int) -> bytes:
    ok, buf = cv2.imencode(
        ".jpg",
        cv2.cvtColor(rgb, cv2.COLOR_RGB2BGR),
        [cv2.IMWRITE_JPEG_QUALITY, quality],
    )
    if not ok:
        raise RuntimeError("JPEG encoding failed")
    return buf.tobytes()


def crop_box(
    points: list[tuple[int, int]], width: int, height: int
) -> tuple[int, int, int, int]:
    """L2 crop: the box around all points plus the margin, clipped to the frame (x0, y0, x1, y1)."""
    xs = [p[0] for p in points]
    ys = [p[1] for p in points]
    x0, y0 = max(0, min(xs) - L2_MARGIN), max(0, min(ys) - L2_MARGIN)
    x1, y1 = min(width, max(xs) + L2_MARGIN + 1), min(height, max(ys) + L2_MARGIN + 1)
    return x0, y0, x1, y1


def build(
    level: int,
    rgb: np.ndarray,
    points: list[tuple[int, int]] | None,
    quality: int,
    seq: int,
    t0: int,
    t1: int,
    t2: int,
    locked: bool = True,
) -> proto.Frame:
    h, w = rgb.shape[:2]
    flags = (proto.FLAG_FACE if points else 0) | (proto.FLAG_LOCKED if locked else 0)
    frame = proto.Frame(
        level, seq, t0, t1, t2, w, h, quality if level != 3 else 0, flags
    )
    if not points:
        return frame
    if level == 1:
        frame.points, frame.payload = list(points), jpeg(rgb, quality)
    elif level == 2:
        x0, y0, x1, y1 = crop_box(points, w, h)
        frame.points, frame.crop_x, frame.crop_y = list(points), x0, y0
        frame.payload = jpeg(np.ascontiguousarray(rgb[y0:y1, x0:x1]), quality)
    else:
        sizes = [len(ids) for _, ids in proto.load_regions()]
        means = regions.region_means(rgb, regions.split_outlines(points, sizes))
        frame.points = list(points)
        frame.payload = b"".join(proto.L3_REGION.pack(*m) for m in means)
    return frame


# ---------------------------------------------------------------- test vectors


def write_vectors(folder: Path = VECTORS) -> None:
    """One message per level from a fixed synthetic frame, with the fields it packed."""
    folder.mkdir(parents=True, exist_ok=True)
    src = SyntheticSource(seed=7)
    rgb, points = src.read(0.25)
    base_t = 1_766_059_200_000_000_000  # 2025-12-18T12:00:00Z
    for level, quality in ((1, 90), (2, 80), (3, 0)):
        seq = 1000 + level
        t0 = base_t + level * 33_333_333
        frame = build(
            level, rgb, points, quality, seq, t0, t0 + 11_000_000, t0 + 15_000_000
        )
        msg = proto.pack(frame)
        assert proto.parse(msg) == frame, "pack/parse round trip"
        (folder / f"l{level}.bin").write_bytes(msg)
        fields = {
            "version": frame.version,
            "level": frame.level,
            "seq": frame.seq,
            "t0_capture_ns": frame.t0_capture_ns,
            "t1_points_ns": frame.t1_points_ns,
            "t2_send_ns": frame.t2_send_ns,
            "width": frame.width,
            "height": frame.height,
            "jpeg_quality": frame.jpeg_quality,
            "flags": frame.flags,
            "points": [list(p) for p in frame.points],
            "crop_x": frame.crop_x,
            "crop_y": frame.crop_y,
            "payload_len": len(frame.payload),
            "payload_sha256": hashlib.sha256(frame.payload).hexdigest(),
            "message_len": len(msg),
        }
        if level == 3:
            fields["l3_means"] = [list(m) for m in frame.l3_means()]
        (folder / f"l{level}.json").write_text(
            json.dumps(fields, indent=1) + "\n", encoding="utf-8"
        )
        print(f"l{level}.bin  {len(msg)} bytes")


# ---------------------------------------------------------------- streaming


class Clock:
    """Phone-side clock offset from time pings: keeps the shortest round trip of the last 60 s."""

    def __init__(self) -> None:
        self.samples: list[tuple[float, int, int]] = []  # (when, round trip, offset)
        self.lock = threading.Lock()

    def pong(self, msg: dict, t_recv: int) -> None:
        t_send, h_recv, h_send = (
            msg["t_phone_send"],
            msg["t_hub_recv"],
            msg["t_hub_send"],
        )
        offset = ((h_recv - t_send) + (h_send - t_recv)) // 2
        rtt = (t_recv - t_send) - (h_send - h_recv)
        now = time.monotonic()
        self.samples = [s for s in self.samples if now - s[0] < 60] + [
            (now, rtt, offset)
        ]

    def best(self) -> tuple[int, int] | None:
        with self.lock:
            if not self.samples:
                return None
            _, rtt, offset = min(self.samples, key=lambda s: s[1])
        return offset, rtt


def stream(args: argparse.Namespace) -> None:
    from websockets.sync.client import connect

    source = (
        SyntheticSource(bpm=args.bpm)
        if args.synthetic
        else CameraSource(args.source, *args.size)
    )
    clock = Clock()
    period = 1.0 / args.fps
    with connect(args.hub, max_size=None, open_timeout=10) as ws:
        print(f"connected to {args.hub}")
        threading.Thread(target=_read_pongs, args=(ws, clock), daemon=True).start()
        start = time.monotonic()
        next_frame, next_ping, next_report = start, start, start + 1
        seq, sent_bytes, sent_frames = 0, 0, 0
        while args.seconds <= 0 or time.monotonic() - start < args.seconds:
            now = time.monotonic()
            if now < next_frame:
                time.sleep(next_frame - now)
            next_frame += period
            t0 = time.time_ns()
            got = source.read(time.monotonic() - start)
            if got is None:
                print("source ended")
                break
            rgb, points = got
            t1 = time.time_ns()
            frame = build(args.level, rgb, points, args.jpeg_q, seq, t0, t1, 0)
            frame.t2_send_ns = time.time_ns()
            msg = proto.pack(frame)
            ws.send(msg)
            seq += 1
            sent_frames += 1
            sent_bytes += len(msg)
            if time.monotonic() >= next_ping:
                ping = {"type": "ping", "t_phone_send": time.time_ns()}
                best = clock.best()
                if best:
                    ping["offset_ns"], ping["rtt_ns"] = best
                ws.send(json.dumps(ping))
                next_ping += PING_EVERY_S
            if time.monotonic() >= next_report:
                best = clock.best()
                off = (
                    f"offset {best[0] / 1e6:+.1f} ms, rtt {best[1] / 1e6:.1f} ms"
                    if best
                    else "no pong yet"
                )
                print(
                    f"{sent_frames:3d} fps  {sent_bytes * 8 / 1e6:6.2f} Mbit/s  face={bool(points)}  {off}"
                )
                sent_frames, sent_bytes = 0, 0
                next_report += 1


def _read_pongs(ws, clock: Clock) -> None:
    """Reader thread: stamps each pong the moment it arrives, so the round trip is not
    inflated by the frame loop."""
    from websockets.exceptions import ConnectionClosed

    while True:
        try:
            text = ws.recv()
        except ConnectionClosed:
            return
        t_recv = time.time_ns()
        if isinstance(text, str):
            msg = json.loads(text)
            if msg.get("type") == "pong":
                clock.pong(msg, t_recv)


def main() -> None:
    p = argparse.ArgumentParser(
        description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter
    )
    p.add_argument(
        "--write-vectors", action="store_true", help="write test-vectors/ and exit"
    )
    p.add_argument("--hub", default="ws://127.0.0.1:8080/ingest")
    p.add_argument(
        "--synthetic", action="store_true", help="made-up face instead of a camera"
    )
    p.add_argument(
        "--bpm", type=float, default=72.0, help="heart rate of the synthetic face"
    )
    p.add_argument(
        "--source", default="0", help="webcam index, video file or stream URL"
    )
    p.add_argument("--level", type=int, choices=(1, 2, 3), default=1)
    p.add_argument("--jpeg-q", type=int, default=95)
    p.add_argument("--fps", type=float, default=30.0)
    p.add_argument("--size", type=int, nargs=2, default=(640, 480), metavar=("W", "H"))
    p.add_argument(
        "--seconds",
        type=float,
        default=0,
        help="stop after this long (0: run until Ctrl+C)",
    )
    args = p.parse_args()
    if args.write_vectors:
        write_vectors()
        return
    with contextlib.suppress(KeyboardInterrupt):
        stream(args)


if __name__ == "__main__":
    main()
