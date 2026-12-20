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
    pending = False
    for line in log.splitlines():
        if re.fullmatch(r"running \d+ tests?", line.strip()):
            pending = True
        if "test result: FAILED" in line:
            raise ValueError("Benchmark tests failed")
        if "test result: ok." in line:
            pending = False
        match = re.search(r"perf (\w+) batch=(\d+) ns=(.*)", line)
        if not match:
            continue
        name, batch, raw = match.groups()
        samples = json.loads(raw)
        row = results.setdefault(name, {"batch": int(batch), "ns": []})
        if not row["batch"] or row["batch"] != int(batch):
            raise ValueError(f"{name} has an invalid or inconsistent batch size")
        if not isinstance(samples, list) or len(samples) != 31 or any(
            type(n) is not int or n < 0 for n in samples
        ):
            raise ValueError(f"{name} requires 31 nonnegative integer durations")
        row["ns"].extend(samples)
        pending = True
    if not results or pending:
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
                print(f"{name} {metric} below timer resolution, use a larger batch", file=sys.stderr)
                if args.max_regression is not None:
                    failed = True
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
