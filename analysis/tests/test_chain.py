import os
import struct

import numpy as np
import pandas as pd
import pytest
from scipy import signal

from rppg_ref import chain, finger, proto, session
from rppg_ref.__main__ import analyse, default_out, summary
from tools import fake_phone

RNG = np.random.default_rng(3)


def synthetic_means(
    bpm: float,
    seconds: float,
    fps: float = 30.0,
    jitter_ms: float = 4.0,
    noise: float = 0.05,
):
    """Irregularly timed R, G, B of skin with a weak pulse, slow light drift and noise."""
    n = int(seconds * fps)
    t = np.arange(n) / fps + RNG.normal(0, jitter_ms / 1000, n)
    t.sort()
    drift = 1 + 0.02 * np.sin(2 * np.pi * 0.05 * t)
    pulse = np.sin(2 * np.pi * bpm / 60 * t)
    base = np.array([190.0, 135.0, 115.0])
    gain = np.array([0.001, 0.003, 0.0012])  # green carries the pulse most
    rgb = base * drift[:, None] * (1 + pulse[:, None] * gain) + RNG.normal(
        0, noise, (n, 3)
    )
    return (t * 1e9).astype(np.int64) + 1_766_000_000_000_000_000, rgb


def test_sosfilt_matches_scipy():
    x = RNG.normal(size=500)
    assert np.allclose(
        chain.sosfilt(chain.SOS, x), signal.sosfilt(chain.SOS, x), atol=1e-12
    )
    assert np.allclose(
        chain.SOS, signal.butter(2, [0.7, 4.0], btype="bandpass", fs=30, output="sos")
    )


def test_resample_bridges_short_gaps_only():
    t = np.array([0.0, 0.1, 0.2, 1.0, 1.1])
    v = np.arange(5, dtype=float)[:, None]
    out = chain.resample(t, v, np.array([0.05, 0.15, 0.5, 1.05, 1.1, 2.0]))
    assert np.allclose(out[[0, 1, 3, 4], 0], [0.5, 1.5, 3.5, 4.0])
    assert np.isnan(out[2, 0]) and np.isnan(out[5, 0])


@pytest.mark.parametrize("bpm", [48, 60, 72, 95, 130, 170])
@pytest.mark.parametrize("algo", ["pos", "chrom"])
def test_finds_the_heart_rate(bpm, algo):
    t_ns, rgb = synthetic_means(bpm, 40)
    means = {
        "forehead": rgb,
        "cheek_right": rgb + RNG.normal(0, 0.05, rgb.shape),
        "cheek_left": rgb.copy(),
    }
    _, _, est = chain.run(t_ns, means, algo)
    assert len(est) in (25, 26)  # one a second from 15 s to about 40 s (times jitter)
    # the forward-only filter needs a few seconds to settle: judge the later windows
    late = est[5:]
    assert all(e.bpm is not None and abs(e.bpm - bpm) <= 1.0 for e in late), [
        e.bpm for e in late
    ]
    assert all(e.quality == "good" for e in late)


def test_noisy_region_gets_little_weight():
    t_ns, rgb = synthetic_means(75, 30)
    junk = rgb + RNG.normal(0, 3.0, rgb.shape)
    _, _, est = chain.run(
        t_ns, {"forehead": rgb, "cheek_right": junk, "cheek_left": rgb.copy()}
    )
    w = dict(zip(est[-1].regions, est[-1].weights, strict=True))
    bpm = est[-1].bpm
    assert w["cheek_right"] < 0.1 and bpm is not None and abs(bpm - 75) <= 1


def test_half_frequency_check_prefers_the_fundamental():
    t = np.arange(chain.WIN) / chain.FS
    p = np.sin(2 * np.pi * 1.1 * t) + 1.6 * np.sin(
        2 * np.pi * 2.2 * t
    )  # harmonic stronger
    bpm, _, halved = chain.heart_rate(p)
    assert halved and abs(bpm - 66) <= 0.5


def test_gap_longer_than_half_a_second_blanks_the_windows_that_contain_it():
    t_ns, rgb = synthetic_means(70, 40)
    t_s = (t_ns - t_ns[0]) / 1e9
    rgb[(t_s > 20) & (t_s < 21)] = np.nan  # face lost for a second
    _, _, est = chain.run(t_ns, {"forehead": rgb})
    covering = [e for e in est if 20_000 <= e.t_end_ms - t_ns[0] // 1_000_000 < 36_000]
    assert covering and all(e.bpm is None and e.quality == "weak" for e in covering)


def test_noise_alone_is_not_good():
    t_ns, rgb = synthetic_means(70, 30)
    flat = np.array([190.0, 135.0, 115.0]) + RNG.normal(0, 0.2, rgb.shape)
    _, _, est = chain.run(t_ns, {"forehead": flat})
    assert sum(e.quality == "good" for e in est) <= 2


def test_finger_beats_give_the_rate():
    t_ms = np.arange(0, 40_000, 10.0) + RNG.normal(0, 0.5, 4000)
    beat = 60 / 66
    phase = (t_ms / 1000 % beat) / beat
    ir = (
        50_000
        - 300 * np.exp(-(((phase - 0.2) / 0.08) ** 2))
        + RNG.normal(0, 5, len(t_ms))
    )
    beats = finger.beats(t_ms, ir)
    hr = finger.window_hr(beats, 30_000)
    assert hr is not None and abs(hr - 66) < 1
    assert finger.window_hr(beats, 2_000) is None  # too few beats yet


def test_finger_gaps():
    t_ms = np.arange(0, 30_000, 10.0)
    beat_ms = 60_000 / 72
    ir = 50_000 - 300 * np.exp(-((((t_ms % beat_ms) / beat_ms - 0.2) / 0.08) ** 2))

    def cut(length_ms):
        keep = (t_ms < 20_000) | (t_ms >= 20_000 + length_ms)
        beats = finger.beats(t_ms[keep], ir[keep])
        assert not ((beats > 20_000) & (beats < 20_000 + length_ms - 10)).any()
        return finger.window_hr(beats, 30_000, t_ms=t_ms[keep])

    assert abs(cut(2_000) - 72) < 1  # the interval across the hole is left out
    assert cut(4_000) is None  # under 12 of the 15 s present


def test_whole_session_from_frames_bin(tmp_path):
    """fake phone L1 frames -> frames.bin as the hub writes it -> reference chain -> 72 bpm."""
    src = fake_phone.SyntheticSource(bpm=72, seed=5)
    base = 1_766_059_200_000_000_000
    msgs, meta = [], []
    for i in range(30 * 25):
        t0 = base + int(i * 1e9 / 30)
        rgb, pts = src.read(i / 30)
        f = fake_phone.build(
            1 if i % 2 else 3, rgb, pts, 92, i, t0, t0, t0
        )  # L1 and L3 mixed
        msgs.append(proto.pack(f))
        meta.append({"seq": i, "t0_phone_ns": t0, "t0_hub_ns": t0 - 5_000_000})
    with (tmp_path / "frames.bin").open("wb") as fh:
        for m in msgs:
            fh.write(struct.pack("<I", len(m)) + m)
    pd.DataFrame(meta).to_csv(tmp_path / "frames_meta.csv", index=False)
    (tmp_path / "events.csv").write_text(
        f"t_ms,kind,text\n{base // 1_000_000},condition,still_lit\n"
    )
    # finger wave at the same rate
    t_ms = np.arange(base / 1e6, base / 1e6 + 25_000, 10.0)
    phase = ((t_ms / 1000) % (60 / 72)) / (60 / 72)
    ir = 50_000 - 300 * np.exp(-(((phase - 0.2) / 0.08) ** 2))
    pd.DataFrame({"t_ms": t_ms, "red": ir, "ir": ir}).to_csv(
        tmp_path / "ref_ppg.csv", index=False
    )

    df = session.load_means(tmp_path)
    assert len(df) == 750 and (tmp_path / "means.csv").exists()
    res = analyse(tmp_path)
    good = res[res["quality"] == "good"]
    assert len(good) >= 8
    assert (good["bpm"] - 72).abs().max() <= 1.0
    assert good["error"].abs().max() <= 2.0
    s = summary(res)
    assert s.loc[0, "condition"] == "still_lit" and s.loc[0, "mae_bpm"] <= 2.0


def test_an_empty_finger_sensor_gives_no_reference(tmp_path):
    """Noise on the empty sensor has peaks too (about 110 bpm on 2026-12-22)."""
    rng = np.random.default_rng(1)
    t = np.arange(0, 40_000, 1000 / 103.3)
    beat = 135_000 - 300 * np.sin(2 * np.pi * 1.2 * t / 1000)
    ir = np.where(t < 20_000, beat, 13_300) + rng.normal(0, 3, len(t))
    pd.DataFrame({"t_ms": t, "ir": ir}).to_csv(tmp_path / "ref_ppg.csv", index=False)
    b, kept = finger.load(tmp_path), finger.load_samples(tmp_path)[0]
    assert abs(finger.window_hr(b, 18_000, t_ms=kept) - 72) < 1
    assert finger.window_hr(b, 38_000, t_ms=kept) is None


def test_optional_steps_off_change_nothing():
    t_ns, rgb = synthetic_means(72, 25)
    _, _, est = chain.run(t_ns, {"forehead": rgb})
    _, _, off = chain.run(t_ns, {"forehead": rgb}, track=False, agree=False)
    assert est == off and all(e.raw_bpm is None and e.agree is None for e in est)


def test_tracker_follows_slowly_and_drops_its_state():
    def power(bpm):
        out = np.full(len(chain.FREQS), 1e-4)
        out[np.argmin(np.abs(chain.FREQS - bpm / 60))] = 1.0
        return out

    tracker = chain.Tracker()
    for _ in range(5):
        first = tracker.step(power(72), False)
    assert first is not None and abs(60 * chain.FREQS[first] - 72) < 0.5
    jump = tracker.step(power(150), False)  # one window elsewhere does not move it
    assert jump is not None and abs(60 * chain.FREQS[jump] - 72) < 5
    tracker.reset()
    fresh = tracker.step(power(150), False)
    assert fresh is not None and abs(60 * chain.FREQS[fresh] - 150) < 0.5
    assert tracker.step(np.zeros(len(chain.FREQS)), False) is None and tracker.state is None
    assert np.allclose(chain.TRANSITION.sum(axis=0), 1)


def test_a_halved_window_does_not_track_the_harmonic():
    power = np.full(len(chain.FREQS), 1e-3)
    best, half = (int(np.argmin(np.abs(chain.FREQS - f))) for f in (2.2, 1.1))
    power[best], power[half] = 1.0, 0.5
    k = chain.Tracker().step(power, True)
    assert k == half


def test_agreement_needs_the_other_method_and_two_regions():
    t = np.arange(chain.WIN) / chain.FS
    at = {bpm: np.sin(2 * np.pi * bpm / 60 * t) for bpm in (72, 75, 110)}
    two = {"forehead": at[72], "cheek_right": at[75], "cheek_left": at[110]}
    one = {"forehead": at[72], "cheek_right": at[110], "cheek_left": at[110]}
    assert chain.agrees(72, two, two)
    assert not chain.agrees(72, one, two)  # the other method finds 110
    assert not chain.agrees(72, two, one)  # only one region
    assert chain.agrees(72, {"forehead": at[72]}, {"forehead": at[72]})  # one region is all
    assert not chain.agrees(72, {}, two)


def test_a_failed_check_marks_the_window_weak():
    t_ns, rgb = synthetic_means(72, 25)
    _, other = synthetic_means(110, 25)
    _, third = synthetic_means(150, 25)
    means = {"forehead": rgb, "cheek_right": other, "cheek_left": third}
    _, _, plain = chain.run(t_ns, means)
    _, _, checked = chain.run(t_ns, means, agree=True)
    failed = [(a, b) for a, b in zip(plain, checked, strict=True) if b.agree is False]
    assert failed
    for a, b in failed:
        assert b.quality == "weak" and (b.bpm, b.snr_db) == (a.bpm, a.snr_db)


def test_options_get_their_own_output_file_and_columns(tmp_path):
    names = [default_out(tmp_path, "pos", t, a).name for t in (False, True) for a in (False, True)]
    assert names == [
        "ref_results_pos.csv",
        "ref_results_pos_agree.csv",
        "ref_results_pos_track.csv",
        "ref_results_pos_track_agree.csv",
    ]
    t_ns, rgb = synthetic_means(72, 20)
    frame = pd.DataFrame({"seq": np.arange(len(t_ns)), "t0_ns": t_ns})
    for name, _ in proto.load_regions():
        for i, c in enumerate("rgb"):
            frame[f"{name}_{c}"] = rgb[:, i]
    frame.to_csv(tmp_path / "means.csv", index=False)
    (tmp_path / "frames.bin").write_bytes(b"")
    os.utime(tmp_path / "frames.bin", (0, 0))  # the cached means are newer
    (tmp_path / "ref_ppg.csv").write_text("t_ms,red,ir\n")
    plain = analyse(tmp_path)
    assert "raw_bpm" not in plain and "agree" not in plain
    both = analyse(tmp_path, track=True, agree=True)
    assert both["raw_bpm"].notna().all() and both["agree"].notna().all()
