"""Sample the two prepared Android apps on a dedicated, unlocked adb device."""

import argparse
import json
import re
import subprocess
import time

PACKAGES = {
    role: "com.largemodgames.spotatui.perf" + role for role in ("base", "after")
}


def adb(*args, check=True, timeout=60):
    return subprocess.run(
        ["adb", *args], capture_output=True, encoding="utf-8",
        errors="replace", timeout=timeout, check=check,
    ).stdout.strip()


def shell(*args, **kwargs):
    return adb("shell", *args, **kwargs)


def pid(pkg):
    return shell("pidof", pkg, check=False).split(" ")[0]


def check_app(pkg, process, active=True):
    shown = any(
        shell("dumpsys activity activities | grep " + label + " | grep -F " + pkg, check=False)
        for label in ("mResumedActivity", "topResumedActivity")
    )
    if shown != active or pid(pkg) != process:
        raise RuntimeError("Device focus or benchmark process changed")


def marks(process, timeout=60):
    out = adb(
        "logcat", "-d", "-v", "raw", "--pid=" + process, "-s", "SpotPerf:I", "*:S",
        timeout=timeout,
    )
    results = []
    for stage, ms in re.findall(r"(?m)^(\w+) (\d+)\s*$", out):
        if stage == "activity":
            results.clear()  # A previous launch may have reused this PID.
        results.append((stage, int(ms)))
    return results


def memory(pkg):
    report = shell("dumpsys", "meminfo", pkg)
    keys = ("TOTAL PSS", "TOTAL RSS", "TOTAL SWAP PSS", "Java Heap", "Native Heap",
            "Graphics", "Private Other", "Code")
    return {
        label: round(int(m[1]) / 1024, 3) for label in keys
        if (m := re.search(re.escape(label) + r":\s*(\d+)", report))
    }


def frames(pkg):
    report = shell("dumpsys", "gfxinfo", pkg)
    keys = ("Total frames rendered", "Janky frames", "50th percentile", "90th percentile",
            "95th percentile", "99th percentile", "Number Missed Vsync", "Number High input latency")
    return {
        label: int(m[1]) for label in keys
        if (m := re.search(label + r":\s*(\d+)", report))
    }


def cpu_time(process):
    row = shell("ps", "-p", process, "-o", "PID,TIME+").splitlines()[-1].split()
    if row[0] != process:
        raise RuntimeError("Missing benchmark process")
    parts = row[-1].split(":")
    seconds = sum(float(x) * 60**i for i, x in enumerate(reversed(parts)))
    return time.perf_counter(), seconds


def launch(pkg, large, state):
    report = shell(
        "am", "start", "-W", "-a", "android.intent.action.MAIN",
        "-c", "android.intent.category.LAUNCHER", "-f", "0x10200000",
        "-n", pkg + "/.MainActivity", "--ez", "bench_library", str(large).lower(),
    )
    if "Status: ok" not in report or "LaunchState: " + state not in report:
        raise RuntimeError(f"Expected {state} Android launch")
    times = re.findall(r"(?m)^(TotalTime|WaitTime): (\d+)", report)
    return dict(LaunchState=state, **{k: int(v) for k, v in times})


def background(pkg, process, delay):
    shell("am start -a android.intent.action.MAIN -c android.intent.category.HOME")
    time.sleep(delay)
    check_app(pkg, process, active=False)


def dwell(pkg, process, duration):
    start = memory(pkg)
    a, c0 = cpu_time(process)
    time.sleep(duration)
    b, c1 = cpu_time(process)
    return dict(start=start, end=memory(pkg), cpu_ms=round((c1 - c0) * 1000),
                elapsed_s=b - a, cpu_one_core=100 * (c1 - c0) / (b - a))


def sample(role, mode, large, duration):
    pkg = PACKAGES[role]
    shell("am", "force-stop", pkg)
    time.sleep(0.45)
    temp = re.search(r"temperature: (\d+)", shell("dumpsys battery | grep temperature", check=False))
    result = dict(variant=role, mode=mode, large=large, tempC=int(temp[1]) / 10 if temp else None)
    result["cold"] = launch(pkg, large, "COLD")
    process = pid(pkg)
    if not process.isdigit():
        raise RuntimeError("Benchmark did not start")
    deadline = time.perf_counter() + 14
    if mode == "dwell":
        time.sleep(5.5 if large else 2.5)
    else:
        time.sleep(4.5 if large else 1.5)
    while True:
        remaining = deadline - time.perf_counter()
        if remaining <= 0:
            raise RuntimeError("Missing benchmark marker")
        result["marks"] = marks(process, timeout=remaining)
        if time.perf_counter() >= deadline:
            raise RuntimeError("Late benchmark marker")
        if ("list" if large else "home") in dict(result["marks"]):
            break
        if pid(pkg) != process:
            raise RuntimeError("Missing benchmark marker")
        time.sleep(0.65)
    check_app(pkg, process)
    if mode == "dwell":
        result["fg"] = dwell(pkg, process, duration)
        check_app(pkg, process)
        result["fg"]["gfx"] = frames(pkg)
        background(pkg, process, 2.5)
        result["bg"] = dwell(pkg, process, duration)
        check_app(pkg, process, active=False)
        return result

    time.sleep(2)
    result["resident"] = memory(pkg)
    result["gfx"] = frames(pkg)
    if mode != "scroll":
        background(pkg, process, 1.6)
        result["background"] = memory(pkg)
        result["return"] = launch(pkg, large, "HOT")
        result["retained_process"] = pid(pkg) == process
        time.sleep(0.65)
        check_app(pkg, process)
    if mode in ("scroll", "resume-scroll"):
        shell("dumpsys", "gfxinfo", pkg, "reset")
        x, y = map(int, re.findall(r"(\d+)x(\d+)", shell("wm", "size"))[-1])
        for _ in range(8):
            check_app(pkg, process)
            shell("input", "swipe", str(x // 2), str(int(y * 0.76)),
                  str(x // 2), str(int(y * 0.29)), "320")
            time.sleep(0.2)
        time.sleep(1.2)
        check_app(pkg, process)
        result["scrolled"] = memory(pkg)
        result["scrollGfx"] = frames(pkg)
    return result


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("mode", choices=("home", "large", "scroll", "resume-scroll", "dwell"))
    parser.add_argument("--pairs", type=int, default=5)
    parser.add_argument("--seconds", type=int, default=30, help="Duration of each CPU sample")
    args = parser.parse_args()
    if args.pairs < 1 or args.seconds < 1:
        parser.error("Expected positive counts")
    for package in PACKAGES.values():
        if not shell("pm", "path", package).startswith("package:"):
            raise RuntimeError(f"Missing test APK {package}")
    for i in range(args.pairs):
        order = 1 if i % 2 == 0 else -1
        sizes = [True, False] if args.mode == "dwell" else [args.mode != "home"]
        for large in sizes[::order]:
            for role in list(PACKAGES)[::order]:
                try:
                    record = sample(role, args.mode, large, args.seconds)
                    print(json.dumps(record), flush=True)
                finally:
                    shell("am", "force-stop", PACKAGES[role])
