"""Heart rate of a recorded session, against the finger sensor.

  uv run python -m rppg_ref <session folder> [--algo pos|chrom] [--out results.csv]

Writes one row per second (window end, camera bpm, SNR, quality, finger bpm, error,
condition) and prints the error per condition.
"""

from __future__ import annotations

import argparse
from pathlib import Path

import numpy as np
import pandas as pd

from . import chain, finger, session


def analyse(folder: Path, algo: str = "pos") -> pd.DataFrame:
    df = session.load_means(folder)
    t_ns, means = session.means_by_region(df)
    _, _, estimates = chain.run(t_ns, means, algo)
    beat_ms = finger.load(folder)
    finger_ms = finger.load_samples(folder)[0]
    events = folder / "events.csv"
    spans = session.conditions(session.load_events(folder)) if events.exists() else []
    rows = []
    for e in estimates:
        ref = finger.window_hr(beat_ms, e.t_end_ms, t_ms=finger_ms) if len(beat_ms) else None
        rows.append(
            {
                "t_end_ms": e.t_end_ms,
                "bpm": e.bpm,
                "snr_db": e.snr_db,
                "quality": e.quality,
                "halved": e.halved,
                "regions": "+".join(e.regions),
                "weights": "+".join(f"{w:.2f}" for w in e.weights),
                "ref_bpm": ref,
                "error": (e.bpm - ref)
                if (e.bpm is not None and ref is not None)
                else None,
                "condition": session.condition_at(spans, e.t_end_ms),
            }
        )
    return pd.DataFrame(rows)


def summary(results: pd.DataFrame) -> pd.DataFrame:
    """Per condition: windows, coverage (good or fair), MAE and share within 5 bpm or 10 %."""
    out = []
    for cond, g in results.groupby("condition", dropna=False):
        shown = g[g["quality"] != "weak"]
        paired = shown.dropna(subset=["error"])
        err = paired["error"].abs()
        within = (
            (err <= np.maximum(5, 0.1 * paired["ref_bpm"])).mean()
            if len(paired)
            else np.nan
        )
        out.append(
            {
                "condition": cond or "(none)",
                "windows": len(g),
                "coverage": len(shown) / len(g) if len(g) else np.nan,
                "paired": len(paired),
                "mae_bpm": err.mean() if len(paired) else np.nan,
                "within_5bpm_or_10pct": within,
            }
        )
    return pd.DataFrame(out)


def main() -> None:
    p = argparse.ArgumentParser(
        description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter
    )
    p.add_argument("session", type=Path)
    p.add_argument("--algo", choices=sorted(chain.ALGOS), default="pos")
    p.add_argument(
        "--out", type=Path, help="CSV file (default: <session>/ref_results_<algo>.csv)"
    )
    args = p.parse_args()
    results = analyse(args.session, args.algo)
    out = args.out or args.session / f"ref_results_{args.algo}.csv"
    results.to_csv(out, index=False)
    print(f"{len(results)} windows -> {out}")
    with pd.option_context(
        "display.width", 120, "display.float_format", "{:.2f}".format
    ):
        print(summary(results).to_string(index=False))


if __name__ == "__main__":
    main()
