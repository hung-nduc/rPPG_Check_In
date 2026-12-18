"""Reference signal chain: colour averages to heart rate, exactly as docs/SIGNAL.md says.

POS, CHROM, the Welch spectrum, the SNR and the region fusion follow the home-server project's
rppg.py (copied and simplified here: no tracking, no recency weighting), so that the Rust hub
can match this code window by window.
"""

from __future__ import annotations

from dataclasses import dataclass, field

import numpy as np

FS = 30.0
LOW, HIGH = 0.7, 4.0
MAX_GAP_S = 0.5
POS_LEN = 48
CHROM_LEN = 48
CHROM_STEP = 24
WIN = 450
STEP = 30
SEG = 300
NFFT = 4096
HALF_SHARE = 0.3
SNR_HALF_WIDTH = 0.1
GOOD_DB, FAIR_DB = 3.0, 0.0

# scipy.signal.butter(2, [0.7, 4.0], btype="bandpass", fs=30, output="sos"), fixed so the Rust
# hub uses the very same numbers.
SOS = np.array(
    [
        [
            0.07909371811698926,
            0.15818743623397852,
            0.07909371811698926,
            1.0,
            -1.0578730338698499,
            0.45331893326639167,
        ],
        [1.0, -2.0, 1.0, 1.0, -1.8104676460327398, 0.8352161615670907],
    ]
)


def quality(snr_db: float | None) -> str:
    if snr_db is None:
        return "weak"
    return "good" if snr_db >= GOOD_DB else "fair" if snr_db >= FAIR_DB else "weak"


# ---------------------------------------------------------------- step 2: resampling


def resample(t_s: np.ndarray, values: np.ndarray, grid: np.ndarray) -> np.ndarray:
    """Linear interpolation of (N, C) values at times t_s onto grid; NaN across long gaps.

    Missing input rows (any NaN) are dropped first, so a gap is measured between the samples
    that exist.
    """
    ok = ~np.isnan(values).any(axis=1)
    t, v = t_s[ok], values[ok]
    out = np.full((len(grid), values.shape[1]), np.nan)
    if len(t) < 2:
        return out
    idx = np.searchsorted(t, grid, side="right")  # t[idx-1] <= g < t[idx]
    inside = (idx > 0) & (idx < len(t))
    exact_end = grid == t[-1]
    i1 = np.where(inside, idx, 0)
    i0 = np.where(inside, idx - 1, 0)
    span = t[i1] - t[i0]
    usable = inside & (span <= MAX_GAP_S) & (span > 0)
    frac = np.where(usable, (grid - t[i0]) / np.where(span > 0, span, 1.0), 0.0)
    interp = v[i0] + frac[:, None] * (v[i1] - v[i0])
    out[usable] = interp[usable]
    out[exact_end] = v[-1]
    return out


def runs(missing: np.ndarray) -> list[tuple[int, int]]:
    """(start, stop) of each run of consecutive present samples."""
    out, start = [], None
    for i, m in enumerate(missing):
        if not m and start is None:
            start = i
        elif m and start is not None:
            out.append((start, i))
            start = None
    if start is not None:
        out.append((start, len(missing)))
    return out


# ---------------------------------------------------------------- step 3: pulse


def _std(x: np.ndarray) -> float:
    s = float(x.std())
    return s if s > 0 else 1e-12


def pos(rgb: np.ndarray) -> np.ndarray:
    """POS (Wang et al. 2017) over one run of evenly sampled (N, 3) colour means."""
    n = len(rgb)
    pulse = np.zeros(n)
    for s in range(n - POS_LEN + 1):
        c = rgb[s : s + POS_LEN] / rgb[s : s + POS_LEN].mean(axis=0)
        s1 = c[:, 1] - c[:, 2]
        s2 = c[:, 1] + c[:, 2] - 2 * c[:, 0]
        h = s1 + (_std(s1) / _std(s2)) * s2
        pulse[s : s + POS_LEN] += h - h.mean()
    return pulse


def chrom(rgb: np.ndarray) -> np.ndarray:
    """CHROM (de Haan and Jeanne 2013), Hann overlap-add, band-passing left to step 4."""
    n = len(rgb)
    pulse = np.zeros(n)
    win = np.hanning(CHROM_LEN)
    for s in range(0, n - CHROM_LEN + 1, CHROM_STEP):
        c = rgb[s : s + CHROM_LEN] / rgb[s : s + CHROM_LEN].mean(axis=0)
        x = 3 * c[:, 0] - 2 * c[:, 1]
        y = 1.5 * c[:, 0] + c[:, 1] - 1.5 * c[:, 2]
        sig = x - (_std(x) / _std(y)) * y
        pulse[s : s + CHROM_LEN] += win * (sig - sig.mean())
    return pulse


ALGOS = {"pos": pos, "chrom": chrom}


# ---------------------------------------------------------------- step 4: band-pass


def sosfilt(sos: np.ndarray, x: np.ndarray) -> np.ndarray:
    """Second-order sections, direct form II transposed, zero initial state (as scipy)."""
    y = np.asarray(x, dtype=np.float64).copy()
    for b0, b1, b2, _a0, a1, a2 in sos:
        z1 = z2 = 0.0
        out = np.empty_like(y)
        for i, xi in enumerate(y):
            yi = b0 * xi + z1
            z1 = b1 * xi - a1 * yi + z2
            z2 = b2 * xi - a2 * yi
            out[i] = yi
        y = out
    return y


def pulse_trace(rgb: np.ndarray, algo: str = "pos") -> np.ndarray:
    """Steps 3 and 4 on a resampled (N, 3) trace with NaN rows: band-passed pulse, NaN where missing."""
    missing = np.isnan(rgb).any(axis=1)
    out = np.full(len(rgb), np.nan)
    for a, b in runs(missing):
        if b - a < POS_LEN:
            continue
        out[a:b] = sosfilt(SOS, ALGOS[algo](rgb[a:b]))
    return out


# ---------------------------------------------------------------- steps 6-9: spectra and estimate

FREQS = np.fft.rfftfreq(NFFT, 1 / FS)
IN_BAND = (FREQS >= LOW) & (FREQS <= HIGH)


def welch(p: np.ndarray) -> np.ndarray:
    win = np.hanning(SEG)
    segs = [p[s : s + SEG] for s in range(0, len(p) - SEG + 1, STEP)]
    return np.mean(
        [np.abs(np.fft.rfft((x - x.mean()) * win, NFFT)) ** 2 for x in segs], axis=0
    )


def periodogram(p: np.ndarray) -> np.ndarray:
    return np.abs(np.fft.rfft((p - p.mean()) * np.hanning(len(p)), NFFT)) ** 2


def snr_db(power: np.ndarray, f0: float) -> float:
    near = (np.abs(FREQS - f0) <= SNR_HALF_WIDTH) | (
        np.abs(FREQS - 2 * f0) <= SNR_HALF_WIDTH
    )
    signal = power[near & IN_BAND].sum()
    noise = power[~near & IN_BAND].sum()
    return float(10 * np.log10(max(signal, 1e-30) / max(noise, 1e-30)))


def peak(power: np.ndarray) -> int:
    band = np.flatnonzero(IN_BAND)
    return int(band[np.argmax(power[band])])


def heart_rate(p: np.ndarray) -> tuple[float, float, bool]:
    """(bpm, SNR dB, half-frequency used) for one fused pulse window."""
    power = welch(p)
    best = peak(power)
    half = int(np.argmin(np.abs(FREQS - FREQS[best] / 2)))
    halved = bool(
        IN_BAND[half]
        and 0 < half < len(power) - 1
        and power[half] >= HALF_SHARE * power[best]
        and power[half] >= power[half - 1]
        and power[half] >= power[half + 1]
    )
    f0 = float(FREQS[half if halved else best])
    return 60 * f0, snr_db(periodogram(p), f0), halved


@dataclass
class Estimate:
    t_end_ms: int
    bpm: float | None
    snr_db: float | None
    quality: str
    regions: list[str] = field(default_factory=list)
    weights: list[float] = field(default_factory=list)
    halved: bool = False


def estimate_window(
    pulses: dict[str, np.ndarray],
) -> tuple[float | None, float | None, list[str], list[float], bool]:
    """Steps 6-9 on one window: {region name: 450 band-passed samples (NaN = missing)}."""
    usable = {k: v / _std(v) for k, v in pulses.items() if not np.isnan(v).any()}
    if not usable:
        return None, None, [], [], False
    names = list(usable)
    total = np.sum([welch(usable[k]) for k in names], axis=0)
    fc = float(FREQS[peak(total)])
    snrs = np.array([snr_db(periodogram(usable[k]), fc) for k in names])
    w = 10 ** (snrs / 10)
    w = w / w.sum()
    fused = np.sum([wi * usable[k] for wi, k in zip(w, names, strict=True)], axis=0)
    bpm, snr, halved = heart_rate(fused)
    return bpm, snr, names, [float(x) for x in w], halved


def run(
    t_ns: np.ndarray,
    means: dict[str, np.ndarray],
    algo: str = "pos",
) -> tuple[np.ndarray, dict[str, np.ndarray], list[Estimate]]:
    """The whole chain for one session.

    t_ns: capture times on the hub clock (N,); means: {region: (N, 3) R, G, B, NaN if missing}.
    Returns the grid (ns), the band-passed pulse per region, and one estimate per second.
    """
    t_s = (t_ns - t_ns[0]) / 1e9
    n_grid = int(np.floor(t_s[-1] * FS)) + 1
    grid_s = np.arange(n_grid) / FS
    pulses = {
        name: pulse_trace(resample(t_s, rgb, grid_s), algo)
        for name, rgb in means.items()
    }
    grid_ns = t_ns[0] + np.round(grid_s * 1e9).astype(np.int64)
    out = []
    for end in range(WIN, n_grid + 1, STEP):
        window = {k: v[end - WIN : end] for k, v in pulses.items()}
        bpm, snr, names, weights, halved = estimate_window(window)
        out.append(
            Estimate(
                int(grid_ns[end - 1] // 1_000_000),
                bpm,
                snr,
                quality(snr),
                names,
                weights,
                halved,
            )
        )
    return grid_ns, pulses, out
