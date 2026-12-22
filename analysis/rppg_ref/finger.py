"""Finger sensor reference: beats from the MAX30102 pulse wave, heart rate per window (docs/SIGNAL.md)."""

from __future__ import annotations

from pathlib import Path

import numpy as np
import pandas as pd
from scipy.signal import butter, find_peaks, sosfiltfilt

FS = 100.0
MIN_BEAT_S = 0.33
MIN_BEATS = 5
GAP_MS = 100.0  # a longer step between two samples is a gap
MIN_PRESENT = 12 / 15  # share of a window that must have data
NO_FINGER = 30_000  # infrared counts: about 13,000 without a finger, 135,000 with one


def gaps(t_ms: np.ndarray) -> np.ndarray:
    """(start, end) of every gap in sorted sample times, one row each."""
    i = np.flatnonzero(np.diff(t_ms) > GAP_MS)
    return np.column_stack([t_ms[i], t_ms[i + 1]])


def beats(t_ms: np.ndarray, ir: np.ndarray) -> np.ndarray:
    """Beat times (ms) from raw infrared counts and their sample times; none inside a gap."""
    order = np.argsort(t_ms)
    t, x = t_ms[order].astype(float), ir[order].astype(float)
    if len(t) < 3 * FS:
        return np.array([])
    grid = np.arange(t[0], t[-1], 1000 / FS)
    even = np.interp(grid, t, x)
    sos = butter(2, [0.7, 4.0], btype="bandpass", fs=FS, output="sos")
    wave = -sosfiltfilt(
        sos, even - even.mean()
    )  # more blood absorbs more light: invert
    peaks, _ = find_peaks(
        wave, distance=int(MIN_BEAT_S * FS), prominence=0.3 * wave.std()
    )
    found = grid[peaks]
    for start, end in gaps(t):  # the interpolated stretch has no beats of its own
        found = found[(found <= start) | (found >= end)]
    return found


def window_hr(
    beat_ms: np.ndarray, t_end_ms: int, win_s: float = 15.0, t_ms: np.ndarray | None = None
) -> float | None:
    """60 / median beat interval over the beats inside (t_end - win, t_end].

    With the sample times `t_ms`: None unless MIN_PRESENT of the window has data, and intervals
    that cross a gap are not counted.
    """
    start_ms = t_end_ms - win_s * 1000
    inside = beat_ms[(beat_ms > start_ms) & (beat_ms <= t_end_ms)]
    if len(inside) < MIN_BEATS:
        return None
    intervals = np.diff(inside)
    if t_ms is not None:
        t = np.sort(t_ms[(t_ms > start_ms) & (t_ms <= t_end_ms)])
        steps = np.diff(t)
        if steps[steps <= GAP_MS].sum() < MIN_PRESENT * win_s * 1000:
            return None
        crosses = np.zeros(len(intervals), bool)
        for start, end in gaps(t):
            crosses |= (inside[:-1] < end) & (inside[1:] > start)
        intervals = intervals[~crosses]
    if not len(intervals):
        return None
    return float(60_000 / np.median(intervals))


def load_samples(session: Path) -> tuple[np.ndarray, np.ndarray]:
    """Sample times (ms) and infrared counts from ref_ppg.csv, only those with a finger on the sensor.

    The rest is left out, so the rules for gaps apply to it.
    """
    path = session / "ref_ppg.csv"
    if not path.exists():
        return np.array([]), np.array([])
    df = pd.read_csv(path)
    df = df[df["ir"] >= NO_FINGER]
    return df["t_ms"].to_numpy(float), df["ir"].to_numpy(float)


def load(session: Path) -> np.ndarray:
    """Beat times (ms) of a session; empty if there is no finger data."""
    t_ms, ir = load_samples(session)
    return beats(t_ms, ir) if len(t_ms) else np.array([])
