"""Golden files for the Rust hub: Python's output at every step of the signal chain.

  uv run python scripts/00_golden.py                      # synthetic session (committed)
  uv run python scripts/00_golden.py --session <master>   # your own master, into golden/<name>/

Writes into hub/tests/golden/<name>/:
  means.csv      t0_ns and R, G, B per region per frame (the chain's input)
  grid.csv       per grid point: resampled R, G, B, raw POS and band-passed POS per region
  estimates.csv  one row per window: t_end_ms, bpm, snr_db, quality, regions, weights
and, for the synthetic set only, vector_means.json: Python's region means of the decoded
test-vector JPEGs, for the Rust JPEG decoding test.

The synthetic run also writes golden/options/ (not for --session), the input and results for the
optional steps: means.csv and estimates_<algo>_<off|track|agree|track_agree>.csv.
"""

from __future__ import annotations

import argparse
import json
import sys
from pathlib import Path

import numpy as np
import pandas as pd

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))

from rppg_ref import chain, proto, session

GOLDEN = proto.REPO / "hub" / "tests" / "golden"


def synthetic_means(seed: int = 11) -> tuple[np.ndarray, dict[str, np.ndarray]]:
    """40 s of irregularly timed colour means at 78 bpm, with light drift, noise and a 1 s face loss."""
    rng = np.random.default_rng(seed)
    n = 40 * 30
    t = np.sort(np.arange(n) / 30 + rng.normal(0, 0.004, n))
    drift = 1 + 0.02 * np.sin(2 * np.pi * 0.05 * t)
    pulse = np.sin(2 * np.pi * 78 / 60 * t) + 0.3 * np.sin(
        2 * np.pi * 2 * 78 / 60 * t + 0.6
    )
    base = {
        "forehead": (190.0, 135.0, 115.0),
        "cheek_right": (200.0, 140.0, 120.0),
        "cheek_left": (198.0, 139.0, 121.0),
    }
    noise = {"forehead": 0.05, "cheek_right": 0.08, "cheek_left": 0.4}
    gain = np.array([0.001, 0.003, 0.0012])
    means = {}
    for name, b in base.items():
        rgb = np.array(b) * drift[:, None] * (1 + pulse[:, None] * gain) + rng.normal(
            0, noise[name], (n, 3)
        )
        rgb[(t > 30.0) & (t < 31.0)] = np.nan  # face lost for a second
        means[name] = rgb
    t_ns = 1_766_059_200_000_000_000 + np.round(t * 1e9).astype(np.int64)
    return t_ns, means


OPTIONS = {"off": {}, "track": {"track": True}, "agree": {"agree": True}}
OPTIONS["track_agree"] = {"track": True, "agree": True}


def option_means(seed: int = 23) -> tuple[np.ndarray, dict[str, np.ndarray]]:
    """100 s made for the optional steps: 72 bpm; a burst of movement at 138 bpm (tracking holds
    on, the plain chain jumps); 1 s of face loss (the tracker starts again); each region at its own
    rate (they disagree); 66 bpm with a stronger second harmonic (halved windows)."""
    rng = np.random.default_rng(seed)
    n = 100 * 30
    t = np.sort(np.arange(n) / 30 + rng.normal(0, 0.004, n))

    def wave(bpm: float, phase: float = 0.0) -> np.ndarray:
        return np.sin(2 * np.pi * bpm / 60 * t + phase)

    base = {
        "forehead": (190.0, 135.0, 115.0),
        "cheek_right": (200.0, 140.0, 120.0),
        "cheek_left": (198.0, 139.0, 121.0),
    }
    gain = np.array([0.001, 0.003, 0.0012])
    movement = np.array([0.002, -0.001, 0.0015])  # a colour change both methods let through
    apart = {"forehead": 72.0, "cheek_right": 102.0, "cheek_left": 135.0}
    harmonic = wave(66) * 0.8 + wave(132, 0.6)
    means = {}
    for name, b in base.items():
        pulse = wave(72)
        pulse = np.where((t >= 55) & (t < 75), wave(apart[name]), pulse)
        pulse = np.where(t >= 75, harmonic, pulse)
        burst = np.where((t >= 24) & (t < 33), 1.6 * wave(138), 0.0)
        rgb = np.array(b) * (1 + pulse[:, None] * gain + burst[:, None] * movement)
        rgb = np.round(rgb + rng.normal(0, 0.08, (n, 3)), 4)
        rgb[(t > 45.0) & (t < 46.0)] = np.nan
        means[name] = rgb
    t_ns = 1_766_059_200_000_000_000 + np.round(t * 1e9).astype(np.int64)
    return t_ns, means


def write_means(folder: Path, t_ns: np.ndarray, means: dict[str, np.ndarray]) -> None:
    cols = {"t0_ns": t_ns}
    for name, rgb in means.items():
        for k, c in enumerate("rgb"):
            cols[f"{name}_{c}"] = rgb[:, k]
    pd.DataFrame(cols).to_csv(folder / "means.csv", index=False, float_format="%.17g")


def write_options(folder: Path, t_ns: np.ndarray, means: dict[str, np.ndarray]) -> None:
    folder.mkdir(parents=True, exist_ok=True)
    write_means(folder, t_ns, means)
    for algo in ("pos", "chrom"):
        for label, options in OPTIONS.items():
            _, _, est = chain.run(t_ns, means, algo, **options)
            pd.DataFrame(
                {
                    "t_end_ms": [e.t_end_ms for e in est],
                    "bpm": [e.bpm for e in est],
                    "snr_db": [e.snr_db for e in est],
                    "quality": [e.quality for e in est],
                    "halved": [e.halved for e in est],
                    "raw_bpm": [e.raw_bpm for e in est],
                    "agree": [e.agree for e in est],
                }
            ).to_csv(folder / f"estimates_{algo}_{label}.csv", index=False, float_format="%.9g")
    print(f"golden files in {folder}")


def write(folder: Path, t_ns: np.ndarray, means: dict[str, np.ndarray]) -> None:
    folder.mkdir(parents=True, exist_ok=True)
    write_means(folder, t_ns, means)

    t_s = (t_ns - t_ns[0]) / 1e9
    n_grid = int(np.floor(t_s[-1] * chain.FS)) + 1
    grid_s = np.arange(n_grid) / chain.FS
    grid = {"k": np.arange(n_grid)}
    for name, rgb in means.items():
        rs = chain.resample(t_s, rgb, grid_s)
        raw = np.full(n_grid, np.nan)
        for a, b in chain.runs(np.isnan(rs).any(axis=1)):
            if b - a >= chain.POS_LEN:
                raw[a:b] = chain.pos(rs[a:b])
        for k, c in enumerate("rgb"):
            grid[f"{name}_{c}"] = rs[:, k]
        grid[f"{name}_pos"] = raw
        grid[f"{name}_pulse"] = chain.pulse_trace(rs, "pos")
    pd.DataFrame(grid).to_csv(folder / "grid.csv", index=False, float_format="%.17g")

    for algo in ("pos", "chrom"):
        _, _, est = chain.run(t_ns, means, algo)
        pd.DataFrame(
            {
                "t_end_ms": [e.t_end_ms for e in est],
                "bpm": [e.bpm for e in est],
                "snr_db": [e.snr_db for e in est],
                "quality": [e.quality for e in est],
                "regions": ["+".join(e.regions) for e in est],
                "weights": ["+".join(f"{w:.6f}" for w in e.weights) for e in est],
            }
        ).to_csv(folder / f"estimates_{algo}.csv", index=False, float_format="%.9g")
    print(f"golden files in {folder}")


def vector_means(folder: Path) -> None:
    sizes = [len(ids) for _, ids in proto.load_regions()]
    out = {}
    for level in (1, 2):
        f = proto.parse((proto.REPO / "test-vectors" / f"l{level}.bin").read_bytes())
        means = session.frame_means(f, sizes)
        assert means is not None, "test vectors have a face"
        out[f"l{level}"] = [list(m) for m in means]
    (folder / "vector_means.json").write_text(
        json.dumps(out, indent=1) + "\n", encoding="utf-8"
    )


def main() -> None:
    p = argparse.ArgumentParser(
        description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter
    )
    p.add_argument("--session", type=Path, help="a recorded master session folder")
    args = p.parse_args()
    if args.session:
        t_ns, means = session.means_by_region(session.load_means(args.session))
        write(GOLDEN / args.session.name, t_ns, means)
    else:
        t_ns, means = synthetic_means()
        write(GOLDEN / "synthetic", t_ns, means)
        vector_means(GOLDEN / "synthetic")
        write_options(GOLDEN / "options", *option_means())


if __name__ == "__main__":
    main()
