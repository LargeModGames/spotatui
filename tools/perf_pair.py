"""Build two trusted checkouts once, then interleave offline benchmarks on this host."""

import argparse
import json
import math
import os
from pathlib import Path
import subprocess
import sys

from perf import read_samples


def build(path):
    command = [
        "cargo", "test", "--no-run", "--locked", "--profile", "bench",
        "--config", "profile.bench.package.spotatui.opt-level=2",
        "--no-default-features", "--features", "telemetry,tui,gui",
        "--lib", "--message-format=json-render-diagnostics",
    ]
    env = dict(os.environ, CARGO_TARGET_DIR=str(path / "target/perf-compare"), CARGO_INCREMENTAL="0",
               CARGO_PROFILE_BENCH_LTO="false", CARGO_PROFILE_BENCH_CODEGEN_UNITS="64")
    run = subprocess.run(command, cwd=path, env=env, stdout=subprocess.PIPE,
                         text=True, encoding="utf-8", check=True)
    # Only the lib test target is requested. Reading Cargo's path avoids
    # accidentally selecting a stale executable by name or modification time.
    binary, = (
        event["executable"] for event in map(json.loads, run.stdout.splitlines())
        if event["reason"] == "compiler-artifact" and event.get("executable")
        and event["profile"]["test"] and event["target"]["name"] == "spotatui"
    )
    return binary


def run_pairs(paths, pairs, out):
    binaries = {name: build(path) for name, path in paths.items()}
    metrics = {}
    for i in range(pairs):
        for name in list(paths)[::1 if i % 2 == 0 else -1]:
            print(f"Pair {i + 1} of {pairs}, {name}", file=sys.stderr)
            test = subprocess.run(
                [binaries[name], "perf_", "--ignored", "--nocapture", "--test-threads=1"],
                cwd=paths[name], stdout=subprocess.PIPE, text=True, encoding="utf-8", check=True,
            )
            keys = read_samples(test.stdout).keys()
            if metrics.setdefault(name, keys) != keys:
                raise ValueError(f"{name} benchmark set changed between runs")
            with (out / f"{name}.log").open("a", encoding="utf-8") as log:
                log.write(test.stdout)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("baseline", type=Path)
    parser.add_argument("candidate", type=Path)
    parser.add_argument("output", type=Path, help="New directory for samples and JSON")
    parser.add_argument("--pairs", type=int, default=5)
    parser.add_argument("--max-regression", type=float)
    args = parser.parse_args()
    paths = dict(before=args.baseline.resolve(), after=args.candidate.resolve())
    if paths["before"] == paths["after"] or args.pairs < 1:
        parser.error("Use two distinct checkouts and a positive number of pairs")
    limit = args.max_regression
    if limit is not None and (not math.isfinite(limit) or limit < 0):
        parser.error("Expected a finite nonnegative percentage")
    out = args.output.resolve()
    out.mkdir(parents=True, exist_ok=False)
    run_pairs(paths, args.pairs, out)
    for name in paths:
        cmd = [sys.executable, Path(__file__).with_name("perf.py"), out / f"{name}.log"]
        if name == "after":
            cmd.extend(["--baseline", out / "before.json"])
            if args.max_regression is not None:
                cmd.extend(["--max-regression", str(args.max_regression)])
        with (out / f"{name}.json").open("w", encoding="utf-8") as report:
            result = subprocess.run(cmd, stdout=report)
        if result.returncode:
            return result.returncode
    return 0


if __name__ == "__main__":
    sys.exit(main())
