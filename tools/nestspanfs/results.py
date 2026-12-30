#!/usr/bin/env python3
"""Check paired exposure of the same workload and summarize the actual traces."""

import json
import math
import statistics
import sys
from pathlib import Path


def summarize(rows):
    seen = set()
    samples = {"raw": [], "mesh": []}
    for r in rows:
        key = (r["mode"], r["writer"], r["round"])
        if key in seen or r["writer"] not in ("a", "b") or r["mode"] not in samples:
            raise ValueError("invalid or duplicate trial")
        if r["op"] != ("new" if r["round"] % 2 else "overwrite"):
            raise ValueError("incorrect trial type")
        seen.add(key)
        if not 0 < r["write_ms"] <= r["total_ms"] < math.inf:
            raise ValueError("inconsistent timestamps")
        previous = 0
        for start, end, status in r["trace"]:
            if not previous <= start <= end < math.inf:
                raise ValueError("invalid reader timing")
            previous = end
        if not r["trace"] or r["trace"][-1][-1] != "ok":
            raise ValueError("missing byte check")
        samples[r["mode"]].append(r["total_ms"])
    expected = {
        (mode, box, i + 1)
        for mode in samples
        for box in "ab"
        for i in range(len(rows) // 4)
    }
    if not rows or expected != seen:
        raise ValueError("incomplete pairs")
    return {
        k: {
            "saves": len(v),
            "median": statistics.median(v),
            "maximum": max(v),
            "first_match": sum(len(r["trace"]) == 1 for r in rows if r["mode"] == k),
        }
        for k, v in samples.items()
    }


def archived():
    root = Path(__file__).parent / "evidence"
    return [
        json.loads((root / name).read_text())
        for name in ("timings.json", "repeat2.json", "repeat3.json")
    ]


def combined(runs):
    for run in runs:
        summarize(run)
    rows = []
    offset = 0
    for run in runs:
        for r in run:
            rows.append({**r, "round": r["round"] + offset})
        offset += len(run) // 4
    return summarize(rows)


def report(results):
    for name, result in results.items():
        print(
            f"{'NestspanFS' if name == 'mesh' else 'raw'}: {result['saves']} saves, median {result['median']:.2f} ms, "
            f"max {result['maximum']:.2f} ms, first match {result['first_match']}"
        )
    print(
        f"Ratio of medians: {results['raw']['median'] / results['mesh']['median']:.2f}x"
    )


if __name__ == "__main__":
    if len(sys.argv) > 1:
        report(
            summarize(
                [
                    json.loads(line)
                    for name in sys.argv[1:]
                    for line in Path(name).read_text().splitlines()
                ]
            )
        )
    else:
        runs = archived()
        for i, rows in enumerate(runs, 1):
            print(f"Run {i}")
            report(summarize(rows))
        print("All samples")
        report(combined(runs))
