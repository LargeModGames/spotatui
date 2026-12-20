"""Run with python -B tools/test_perf.py."""

import json
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path
from unittest.mock import patch

import perf_pair
from perf import read_samples


def run(samples, batch=1):
    line = f"test example ... perf list batch={batch} ns={json.dumps(samples)}"
    return f"running 1 test\n{line}\nok\n\ntest result: ok. 1 passed\n"


class Benchmarks(unittest.TestCase):
    def test_pools_runs_and_uses_nearest_rank_for_the_tail(self):
        log = run(list(range(31))) + run(list(range(31, 62)))
        row = read_samples(log)["list"]
        self.assertEqual(row["median_ns"], 30.5)
        self.assertEqual(row["p95_ns"], 58)

    def test_rejects_bad_samples_or_an_incomplete_last_run(self):
        valid = run([1] * 31)
        for invalid in (
            "running 1 test\n",
            run([1] * 30),
            run([1] * 31, batch=2),
            run([1] * 31, batch=0),
            run([1] * 30 + [-1]),
            run([True] * 31),
            run([float("nan")] * 31),
            valid.split("test result:")[0],
            valid.split("]")[0],
            valid.replace("ok.", "FAILED."),
        ):
            with self.subTest(log=invalid), self.assertRaises(ValueError):
                read_samples(valid + invalid)

    def test_zero_baseline_only_fails_a_threshold_check(self):
        with tempfile.TemporaryDirectory() as directory:
            baseline = Path(directory) / "baseline.json"
            baseline.write_text(json.dumps(read_samples(run([0] * 31))))
            log = Path(directory) / "candidate.log"
            log.write_text(run([100] * 31))
            cmd = [sys.executable, Path(__file__).with_name("perf.py"), log, "--baseline", baseline]
            for flags, status in (([], 0), (["--max-regression", "20"], 1)):
                result = subprocess.run(cmd + flags, capture_output=True, text=True)
                self.assertIn("larger batch", result.stderr)
                self.assertEqual(result.returncode, status)

    def test_threshold_catches_a_tail_regression_with_unchanged_median(self):
        with tempfile.TemporaryDirectory() as directory:
            baseline = Path(directory) / "baseline.json"
            baseline.write_text(json.dumps(read_samples(run([100] * 31))))
            log = Path(directory) / "candidate.log"
            for tail, status in ((120, 0), (121, 1)):
                log.write_text(run([100] * 29 + [tail, tail]))
                result = subprocess.run(
                    [
                        sys.executable,
                        Path(__file__).with_name("perf.py"),
                        log,
                        "--baseline",
                        baseline,
                        "--max-regression",
                        "20",
                    ],
                    capture_output=True,
                    text=True,
                )
                self.assertIn("p95_ns", result.stderr)
                self.assertEqual(result.returncode, status)

    def test_comparison_alternates_and_keeps_each_build_separate(self):
        with tempfile.TemporaryDirectory() as folder:
            out = Path(folder)
            paths = {"before": out / "before", "after": out / "after"}
            with patch.object(perf_pair, "build", side_effect=str), patch.object(
                perf_pair.subprocess, "run"
            ) as launch:
                launch.return_value.stdout = run([17] * 31)
                perf_pair.run_pairs(paths, 2, out)
                self.assertEqual(
                    [c.kwargs["cwd"].name for c in launch.call_args_list],
                    ["before", "after", "after", "before"],
                )
            for name in paths:
                data = read_samples((out / f"{name}.log").read_text())
                self.assertEqual(len(data["list"]["ns"]), 62)

    def test_comparison_rejects_a_metric_missing_from_a_single_pair(self):
        with tempfile.TemporaryDirectory() as folder:
            out = Path(folder)
            log = run([1] * 31)
            results = [
                subprocess.CompletedProcess([], 0, stdout=data)
                for data in [log, log, log.replace("list", "new_name")]
            ]
            with patch.object(perf_pair, "build", return_value="probe"), patch.object(
                perf_pair.subprocess, "run", side_effect=results
            ), self.assertRaisesRegex(ValueError, "benchmark set changed"):
                perf_pair.run_pairs({"before": out, "after": out}, 2, out)

if __name__ == "__main__":
    unittest.main()
