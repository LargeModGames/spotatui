"""Summarize one or more complete offline benchmark runs from cargo test."""

import argparse
import json
import math
import re
import statistics
import sys
from pathlib import Path


def read_samples(log):
    results = {}
    for name, batch, raw in re.findall(r"perf (\w+) batch=(\d+) ns=(\[[^\n]*\])", log):
        samples = json.loads(raw)
        row = results.setdefault(name, {"batch": int(batch), "ns": []})
        if row["batch"] != int(batch) or len(samples) != 31:
            raise ValueError(f"{name} has inconsistent batches or sample counts")
        row["ns"].extend(samples)
    if not results or "test result: ok." not in log or "test result: FAILED" in log:
        raise ValueError("Expected successful test output with benchmark samples")
    for row in results.values():
        samples = sorted(row["ns"])
        row["median_ns"] = statistics.median(samples)
        row["p95_ns"] = samples[math.ceil(0.95 * len(samples)) - 1]
    return results


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("log", type=Path)
    parser.add_argument("--baseline", type=Path, help="JSON from a matching run")
    parser.add_argument(
        "--max-regression",
        type=float,
        help="Fail above this percentage increase in median or p95",
    )
    args = parser.parse_args()
    if args.max_regression is not None:
        if not args.baseline:
            parser.error("--max-regression requires --baseline")
        if not math.isfinite(args.max_regression) or args.max_regression < 0:
            parser.error("Expected a finite nonnegative percentage")
    results = read_samples(args.log.read_text(encoding="utf-8-sig"))
    print(json.dumps(results, indent=2, sort_keys=True))
    if not args.baseline:
        return 0

    failed = False
    baseline = json.loads(args.baseline.read_text(encoding="utf-8-sig"))
    if not baseline:
        parser.error("Expected a baseline with at least one benchmark")
    for name, old in baseline.items():
        if name not in results or old["batch"] != results[name]["batch"]:
            print(f"{name} missing or batch size changed", file=sys.stderr)
            failed = True
            continue
        for metric in ("median_ns", "p95_ns"):
            before, after = old[metric], results[name][metric]
            if not before:
                print(f"{name} {metric} below timer resolution", file=sys.stderr)
                continue
            delta = 100 * (after - before) / before
            print(
                f"{name} {metric} {before} -> {after} ({delta:+.1f}%)",
                file=sys.stderr,
            )
            if args.max_regression is not None and delta > args.max_regression:
                failed = True
    return int(failed)


if __name__ == "__main__":
    sys.exit(main())
