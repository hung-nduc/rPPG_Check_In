import hashlib
import json

import numpy as np
import pytest

from rppg_ref import proto, regions
from tools import fake_phone

VECTORS = proto.REPO / "test-vectors"


@pytest.mark.parametrize("level", [1, 2, 3])
def test_vectors_parse_to_their_fields(level):
    msg = (VECTORS / f"l{level}.bin").read_bytes()
    want = json.loads((VECTORS / f"l{level}.json").read_text(encoding="utf-8"))
    f = proto.parse(msg)
    assert len(msg) == want["message_len"]
    for key in (
        "version",
        "level",
        "seq",
        "t0_capture_ns",
        "t1_points_ns",
        "t2_send_ns",
        "width",
        "height",
    ):
        assert getattr(f, key) == want[key], key
    assert (f.jpeg_quality, f.flags, f.crop_x, f.crop_y) == (
        want["jpeg_quality"],
        want["flags"],
        want["crop_x"],
        want["crop_y"],
    )
    assert [list(p) for p in f.points] == want["points"]
    assert hashlib.sha256(f.payload).hexdigest() == want["payload_sha256"]
    if level == 3:
        assert np.allclose(f.l3_means(), want["l3_means"])


def test_header_offsets_are_as_documented():
    f = proto.Frame(1, 0x01020304, -2, 3, 4, 640, 480, 95, 1, [(7, 8)], 9, 10, b"xy")
    msg = proto.pack(f)
    assert msg[0:2] == b"RP" and msg[2] == 1 and msg[3] == 1
    assert msg[4:8] == bytes([4, 3, 2, 1])  # little-endian
    assert int.from_bytes(msg[8:16], "little", signed=True) == -2
    assert (
        int.from_bytes(msg[32:34], "little") == 640 and msg[36] == 95 and msg[37] == 1
    )
    assert int.from_bytes(msg[38:40], "little") == 1
    assert msg[40:44] == bytes([7, 0, 8, 0]) and msg[44:48] == bytes([9, 0, 10, 0])
    assert msg[48:] == b"xy"


@pytest.mark.parametrize(
    "bad",
    [
        b"",
        b"XX" + bytes(42),
        b"RP\x02" + bytes(41),
        b"RP\x01\x04" + bytes(40),
        b"RP\x01\x01" + bytes(34) + b"\x05\x00",
    ],
)
def test_malformed_messages_are_rejected(bad):
    with pytest.raises(proto.ProtocolError):
        proto.parse(bad)


def test_no_face_frame_has_no_points_or_payload():
    rgb = np.zeros((48, 64, 3), np.uint8)
    f = fake_phone.build(1, rgb, None, 90, 5, 1, 2, 3)
    assert not f.face and f.points == [] and f.payload == b""
    assert proto.parse(proto.pack(f)) == f


def test_region_point_list_has_30_points():
    ids = proto.region_point_ids()
    assert len(ids) == 30 and len(set(ids)) == 30


def test_polygon_mask_uses_pixel_centres():
    # square from (1, 1) to (3, 3): pixel centres 1.5 and 2.5 are inside in both axes
    m = regions.polygon_mask([(1, 1), (3, 1), (3, 3), (1, 3)], 5, 5)
    assert m.sum() == 4 and m[1:3, 1:3].all()
    # a triangle never sets pixels outside the frame
    m = regions.polygon_mask([(-5, -5), (10, 2), (2, 10)], 4, 4)
    assert m.shape == (4, 4)


def test_skin_mask_accepts_skin_and_rejects_blue():
    px = np.array([[196, 140, 118], [40, 60, 200]], np.uint8)
    assert regions.skin_mask(px).tolist() == [True, False]


def test_region_means_with_crop_offset_match_full_frame():
    rng = np.random.default_rng(0)
    rgb = np.full((60, 80, 3), (196, 140, 118), np.uint8) + rng.integers(
        0, 3, (60, 80, 3), dtype=np.uint8
    )
    outline = [[(10.0, 10.0), (40.0, 12.0), (30.0, 40.0)]]
    full = regions.region_means(rgb, outline)
    crop = regions.region_means(rgb[5:50, 8:60], outline, offset=(8, 5))
    assert full == crop and full[0][3] > 0
