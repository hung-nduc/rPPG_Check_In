"""Writes the shared synthetic finger pulses and finger.py's heart rate for them, for the Rust tests.

uv run python -m tools.finger_golden
"""

from __future__ import annotations

from pathlib import Path

import numpy as np

from rppg_ref import finger

OUT = Path(__file__).resolve().parents[2] / "hub" / "tests" / "golden" / "finger"
RATE = 103.3
SECONDS = 30.0


def pulse(bpm: np.ndarray, seed: int) -> tuple[np.ndarray, np.ndarray]:
    """Times (ms) and infrared counts of a wave whose rate at each sample is `bpm`."""
    rng = np.random.default_rng(seed)
    t_ms = np.round(np.arange(len(bpm)) * 1000 / RATE, 3)
    phase = np.cumsum(bpm / 60 / RATE) % 1
    ir = 50_000 - 300 * np.exp(-(((phase - 0.3) / 0.13) ** 2)) + rng.normal(0, 5, len(bpm))
    return t_ms, np.round(ir)


def main() -> None:
    OUT.mkdir(parents=True, exist_ok=True)
    n = int(SECONDS * RATE)
    cases = {"steady72": np.full(n, 72.0), "drift110to80": np.linspace(110.0, 80.0, n)}
    rows = ["name,bpm"]
    for seed, (name, bpm) in enumerate(cases.items(), 1):
        t_ms, ir = pulse(bpm, seed)
        # As the hub does live: only the last window is filtered.
        last = t_ms > t_ms[-1] - 15_000
        hr = finger.window_hr(finger.beats(t_ms[last], ir[last]), t_ms[-1], t_ms=t_ms[last])
        assert hr is not None
        rows.append(f"{name},{hr:.4f}")
        lines = [f"{t:.3f},{x:.0f}" for t, x in zip(t_ms, ir)]
        (OUT / f"{name}.csv").write_text("t_ms,ir\n" + "\n".join(lines) + "\n", newline="\n")
    (OUT / "expected.csv").write_text("\n".join(rows) + "\n", newline="\n")
    print("\n".join(rows))


if __name__ == "__main__":
    main()
