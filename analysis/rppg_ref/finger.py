"""Finger sensor reference: beats from the MAX30102 pulse wave, heart rate per window (docs/SIGNAL.md)."""

from __future__ import annotations

from pathlib import Path

import numpy as np
import pandas as pd
from scipy.signal import butter, find_peaks, sosfiltfilt

FS = 100.0
MIN_BEAT_S = 0.33
MIN_BEATS = 5


def beats(t_ms: np.ndarray, ir: np.ndarray) -> np.ndarray:
    """Beat times (ms) from raw infrared counts and their sample times."""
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
    return grid[peaks]


def window_hr(beat_ms: np.ndarray, t_end_ms: int, win_s: float = 15.0) -> float | None:
    """60 / median beat interval over the beats inside (t_end - win, t_end]."""
    inside = beat_ms[(beat_ms > t_end_ms - win_s * 1000) & (beat_ms <= t_end_ms)]
    if len(inside) < MIN_BEATS:
        return None
    return float(60_000 / np.median(np.diff(inside)))


def load(session: Path) -> np.ndarray:
    """Beat times (ms) of a session, from ref_ppg.csv; empty if there is no finger data."""
    path = session / "ref_ppg.csv"
    if not path.exists():
        return np.array([])
    df = pd.read_csv(path)
    if df.empty:
        return np.array([])
    return beats(df["t_ms"].to_numpy(float), df["ir"].to_numpy(float))
