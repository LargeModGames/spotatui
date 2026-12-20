"""Instrument after Expo prebuild or time Search and Library on a dedicated Android phone."""

import argparse
import json
import re
import time
from pathlib import Path

from measure import PACKAGES, check_app, marks, pid, shell
from prepare import edit


def instrument(role):
    app = Path("target") / ("perf" + role) / "mobile/app"
    config = json.loads((app / "app.json").read_text(encoding="utf-8"))
    if config["expo"]["android"]["package"] != PACKAGES[role]:
        raise ValueError("Expected the temporary benchmark app")
    activity, = (app / "android/app/src/main/java").rglob("MainActivity.kt")
    edit(activity, [("class MainActivity : ReactActivity() {", """class MainActivity : ReactActivity() {
  override fun dispatchTouchEvent(event: android.view.MotionEvent): Boolean {
    if (event.actionMasked == android.view.MotionEvent.ACTION_DOWN) {
      android.util.Log.i("SpotPerf", "touch " + (android.os.SystemClock.elapsedRealtime() - android.os.Process.getStartElapsedRealtime()))
    }
    return super.dispatchTouchEvent(event)
  }
""")])
    module = app / "modules/spotatui-core/android/src/main/java/expo/modules/spotatuicore"
    edit(module / "SpotatuiCoreModule.kt", [
        ('if (stage == "layoutHome") appContext', 'if (stage.startsWith("layout")) appContext'),
        ('Bench.mark("frameHome")\n            a.reportFullyDrawn()',
         'Bench.mark(stage.replaceFirst("layout", "frame"))\n            if (stage == "layoutHome") a.reportFullyDrawn()'),
    ])
    for tab in ("search", "library"):
        path = app / "src/app/(tabs)" / (tab + ".tsx")
        edit(path, [("<View style={styles.screen}>",
                     '<View style={styles.screen} onLayout={()=>Bench.bench("layout' + tab.title() + '")}>')])
        source = path.read_text(encoding="utf-8")
        path.write_text("import Bench from '../../../modules/spotatui-core/src/SpotatuiCoreModule';\n" + source,
                        encoding="utf-8")


def measure(role, deadline, width, y):
    pkg = PACKAGES[role]
    shell("am", "force-stop", pkg)
    time.sleep(0.45)
    # Keep launch, delay, foreground check and tap on device to avoid USB latency.
    report = shell(f"""
report=$(am start -W -a android.intent.action.MAIN -c android.intent.category.LAUNCHER \
-f 0x10200000 -n {pkg}/.MainActivity --ez bench_library false)
echo "$report"
gap=$(echo "$report" | awk -v deadline={deadline} '/^TotalTime:/ {{ if ($2<deadline) printf "%.3f", (deadline-$2)/1000; else print 0 }}')
if [ -n "$gap" ] && [ "$gap" != 0 ]; then sleep "$gap"; fi
if dumpsys activity activities | grep -E "(mResumedActivity|topResumedActivity)" | grep -Fq "{pkg}/"; then
  input tap {width // 2} {y} && echo SPOT_INPUT
fi""")
    if not all(key in report for key in ("Status: ok", "LaunchState: COLD", "SPOT_INPUT")):
        raise RuntimeError("Missing foreground test launch")
    process = pid(pkg)
    if not process.isdigit():
        raise RuntimeError("Missing benchmark PID")

    def after_tap():
        time.sleep(0.85)
        check_app(pkg, process)
        return dict(marks(process))

    search = after_tap()
    first = "layoutSearch" in search or "frameSearch" in search
    if not first:
        shell("input", "tap", str(width // 2), str(y))
        search = after_tap()
    frame_deadline = time.perf_counter() + 3
    while "frameSearch" not in search:
        remaining = frame_deadline - time.perf_counter()
        if remaining <= 0:
            raise RuntimeError("Search not reached")
        search = dict(marks(process, timeout=remaining))
        if time.perf_counter() >= frame_deadline:
            raise RuntimeError("Late Search frame")
        if "frameSearch" not in search:
            time.sleep(0.1)
    check_app(pkg, process)
    shell("input", "tap", str(width * 5 // 6), str(y))
    if "frameLibrary" not in after_tap():
        raise RuntimeError("Library not reached")
    stamps = marks(process)
    times = dict(reversed(stamps))
    taps = [ms for k, ms in stamps if k == "touch"]
    if len(taps) != (2 if first else 3) or not (
        taps[-2] <= times["layoutSearch"] <= times["frameSearch"]
        <= taps[-1] <= times["layoutLibrary"] <= times["frameLibrary"]
    ):
        raise RuntimeError("Unexpected touch or frame order")
    cold = {k: int(v) for k, v in re.findall(r"(?m)^(TotalTime|WaitTime): (\d+)", report)}
    return dict(variant=role, deadline=deadline, cold=cold, firstSucceeded=first, marks=stamps,
                openSearch=times["frameSearch"] - taps[-2], openLibrary=times["frameLibrary"] - taps[-1])


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--instrument", choices=PACKAGES, help="Change only this prebuilt test project")
    parser.add_argument("--pairs", type=int, default=5)
    parser.add_argument("--deadline", type=int, default=610, help="Minimum launch delay in ms")
    args = parser.parse_args()
    if args.instrument:
        instrument(args.instrument)
    else:
        if args.pairs < 1 or args.deadline < 0:
            parser.error("Expected positive pairs and nonnegative delay")
        width, height = map(int, re.findall(r"(\d+)x(\d+)", shell("wm", "size"))[-1])
        density = int(re.findall(r"density:\s*(\d+)", shell("wm", "density"))[-1]) / 160
        for i in range(args.pairs):
            for role in list(PACKAGES)[::1 if i % 2 == 0 else -1]:
                try:
                    record = measure(role, args.deadline, width, round(height - density * 76))
                    print(json.dumps(record), flush=True)
                finally:
                    shell("am", "force-stop", PACKAGES[role])
