"""Phone-only heart rate against the hub's, from the same seconds of video.

  uv run python scripts/30_phone_vs_hub.py <session folder> [--db <rppg.sqlite>]

Reads <session>/phone_hr.csv (rppg/phone/hr) and the hub's hr_results rows of the same session
(the database is <data root>/rppg.sqlite, two folders above the session folder by default).
Windows are matched by nearest end time within 500 ms.
"""

from __future__ import annotations

import argparse
import sqlite3
import sys
from pathlib import Path

import pandas as pd

TOLERANCE_MS = 500


def main() -> int:
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawTextHelpFormatter)
    ap.add_argument("session", type=Path)
    ap.add_argument("--db", type=Path, default=None)
    args = ap.parse_args()
    session = args.session.resolve()
    db = args.db or session.parent.parent / "rppg.sqlite"

    phone = pd.read_csv(session / "phone_hr.csv").dropna(subset=["bpm"]).sort_values("t_ms")
    with sqlite3.connect(db) as con:
        hub = pd.read_sql_query(
            "SELECT t_ms, bpm, snr_db, quality FROM hr_results WHERE session = ? AND bpm IS NOT NULL",
            con,
            params=(session.name,),
        ).sort_values("t_ms")
    if phone.empty or hub.empty:
        print(f"nothing to compare: phone {len(phone)} windows, hub {len(hub)} windows")
        return 1

    pairs = pd.merge_asof(
        phone,
        hub,
        on="t_ms",
        direction="nearest",
        tolerance=TOLERANCE_MS,
        suffixes=("_phone", "_hub"),
    ).dropna(subset=["bpm_hub"])
    if pairs.empty:
        print(f"no phone window within {TOLERANCE_MS} ms of a hub window (clock offset?)")
        return 1
    diff = (pairs["bpm_phone"] - pairs["bpm_hub"]).abs()
    same_quality = (pairs["quality_phone"] == pairs["quality_hub"]).mean()
    print(f"matched windows: {len(pairs)} (phone {len(phone)}, hub {len(hub)})")
    print(f"|bpm diff|: mean {diff.mean():.2f}, max {diff.max():.2f}")
    print(f"same quality label: {same_quality:.0%}")
    print(f"phone cpu_ms per window: mean {phone['cpu_ms'].mean():.1f}")
    return 0


if __name__ == "__main__":
    sys.exit(main())
