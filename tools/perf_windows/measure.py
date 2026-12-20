"""Run from the repo root on Windows with Python, psutil and pywin32.

Builds trusted local revisions in isolated copies. Prints JSON lines to stdout.
The two frontends use the same in-memory 20,000-track data and fresh XDG homes.
Uses the release profiles. Cargo environment overrides apply to both builds.
"""

import argparse
import ctypes
import io
import json
import os
import shutil
import subprocess
import sys
import tempfile
import time
import zipfile
from pathlib import Path

import psutil
import win32api
import win32con
import win32event
import win32process
import win32service

HERE = Path(__file__).resolve().parent
# Match the Windows console release in .github/workflows/cd.yml.
FEATURES = (
    "telemetry,tui,streaming,discord-rpc,cover-art,self-update,scripting,mcp-server,ai-dj,"
    "audio-viz-cpal,windows-media,local-files,subsonic,internet-radio,youtube,youtube-video,qobuz,soloist"
)


def inject(path, anchor, code, *, after=False):
    source = path.read_text(encoding="utf-8")
    if source.count(anchor) != 1:
        raise ValueError(f"{path} expected one occurrence of {anchor!r}")
    replacement = anchor + "\n" + code if after else code + "\n" + anchor
    path.write_text(source.replace(anchor, replacement), encoding="utf-8")


def build(ref, dest, kind):
    rev = subprocess.check_output(
        ["git", "rev-parse", "--verify", "--end-of-options", ref + "^{commit}"],
        text=True,
    ).strip()
    archive = subprocess.check_output(
        [
            "git",
            "archive",
            "--format=zip",
            rev,
            "Cargo.toml",
            "Cargo.lock",
            "src",
            "build.rs",
            "assets",
            "gui",
            "desktop",
            "CHANGELOG.md",
            "announcements.json",
            "README.md",
        ]
    )
    with zipfile.ZipFile(io.BytesIO(archive)) as files:
        files.extractall(dest)
    fixture = (HERE / "library.rs").read_text(encoding="utf-8")
    cargo = ["cargo", "build", "--release", "--locked"]
    if kind == "desktop":
        inject(
            dest / "src/runtime/gui.rs",
            "  boot_done.send_replace(Some(Arc::clone(&app)));",
            fixture,
        )
        inject(
            dest / "desktop/src/main.rs",
            "    .inner_size(1280.0, 800.0)",
            """
    .focused(false)
    .skip_taskbar(true)
    .data_directory(std::env::current_dir()?.join("view"))
    .initialization_script(std::fs::read_to_string("probe.js")?)
    .on_document_title_changed(|window, title| {
      if title.starts_with("bench-") && title.len() < 150 {
        use std::io::Write;
        let mut f = std::fs::OpenOptions::new().create(true).append(true).open("markers").unwrap();
        writeln!(f, "{title}").unwrap();
        if title.starts_with("bench-list-") {
          std::thread::spawn(move || {
            while !std::path::Path::new("list.sampled").exists() {
              std::thread::sleep(std::time::Duration::from_millis(50));
            }
            window.eval("window.listSampled = true").unwrap();
          });
        }
      }
    })""",
        )
        config = dest / "desktop/tauri.conf.json"
        data = json.loads(config.read_text(encoding="utf-8"))
        data["identifier"] = f"com.largemodgames.spotatuiperf{os.getpid()}"
        config.write_text(json.dumps(data), encoding="utf-8")
        for command in [["ci"], ["run", "build"]]:
            subprocess.run(
                [shutil.which("npm.cmd"), *command],
                cwd=dest / "gui",
                stdout=sys.stderr,
                check=True,
            )
        cargo += ["--manifest-path", "desktop/Cargo.toml"]
        binary = "spotatui-desktop.exe"
    else:
        inject(
            dest / "src/runtime/startup.rs",
            '  // The UI must run in the "main" thread',
            fixture,
        )
        runner = dest / "src/tui/runner.rs"
        inject(
            runner,
            "  let mut is_first_render = true;",
            """  let mut measured_table = false;
  let mut waited = false;
  let mut drawn_at = None;""",
        )
        inject(
            runner,
            "      let active_block = app.get_current_route().active_block;",
            """      let home_frame = app.get_current_route().id == RouteId::Home;
      let list_frame = active_block == ActiveBlock::TrackTable && app.track_table.tracks.len() == 20_000;""",
            after=True,
        )
        # Capture state under the lock, but mark readiness only after the flush.
        inject(
            runner,
            "      draw_and_flush?;",
            """      if is_first_render {
        assert!(home_frame);
        std::fs::write("home", "")?;
        drawn_at = Some(std::time::Instant::now());
      }
      if !measured_table && list_frame {
        std::fs::write("list", "")?;
        measured_table = true;
      }""",
            after=True,
        )
        inject(
            runner,
            "      is_first_render = false;",
            """
      let nanos = drawn_at.take().unwrap().elapsed().as_nanos();
      std::fs::write("startup", format!("{nanos} {waited}"))?;""",
        )
        inject(
            runner,
            "    match events.next()? {",
            """
    waited = true;
    if std::path::Path::new("stop").exists() {
      app.lock().await.close_io_channel();
      break;
    }""",
        )
        cargo += ["--bin", "spotatui", "--no-default-features", "--features", FEATURES]
        binary = "spotatui.exe"
    target = HERE.parents[1] / "target/windows-performance"
    env = dict(os.environ, CARGO_TARGET_DIR=str(target))
    subprocess.run(cargo, cwd=dest, env=env, stdout=sys.stderr, check=True)
    exe = dest / binary
    shutil.copyfile(target / "release" / binary, exe)
    return rev, exe


def prepare(profile, source, static_banner=False):
    env = dict(
        os.environ,
        SPOTATUI_SKIP_UPDATE="1",
        WEBVIEW2_USER_DATA_FOLDER=str(profile / "view"),
    )
    for name in ("CONFIG", "STATE", "CACHE", "DATA"):
        (profile / name / "spotatui").mkdir(parents=True)
        env[f"XDG_{name}_HOME"] = str(profile / name)
    state = profile / "STATE/spotatui"
    env["SPOTATUI_LAST_SESSION_PATH"] = str(state / "last_session.yml")
    announcements = json.loads(
        (source / "announcements.json").read_text(encoding="utf-8")
    )
    seen = [item["id"] for item in announcements["announcements"]]
    (state / "state.yml").write_text(
        "first_run_complete: true\nvolume_percent: 36\nseen_announcement_ids: "
        + json.dumps(seen)
        + "\n"
    )
    banner = "  banner_gradient: false\n" if static_banner else ""
    (profile / "CONFIG/spotatui/config.yml").write_text(
        f"behavior:\n{banner}  enable_media_keys: false\n  enable_discord_rpc: false\n"
        "  disable_auto_update: true\n  enable_global_song_count: false\n"
        "  enable_announcements: false\n  language: en\n"
    )
    shutil.copyfile(HERE / "window.js", profile / "probe.js")
    return env


_cycles = ctypes.WinDLL("kernel32", use_last_error=True).QueryProcessCycleTime
_cycles.argtypes = [ctypes.c_void_p, ctypes.POINTER(ctypes.c_ulonglong)]


def cycles(pid):
    # CPU seconds can be rounded to zero for short windows.
    handle = win32api.OpenProcess(0x1000, False, pid)  # PROCESS_QUERY_LIMITED_INFORMATION
    try:
        value = ctypes.c_ulonglong()
        if not _cycles(int(handle), ctypes.byref(value)):
            raise ctypes.WinError(ctypes.get_last_error())
        return value.value
    finally:
        handle.Close()


def usage(host):
    result = []
    for proc in [host, *host.children(recursive=True)]:
        try:
            with proc.oneshot():
                role = (
                    "host"
                    if proc == host
                    else next(
                        (
                            arg[7:]
                            for arg in proc.cmdline()
                            if arg.startswith("--type=")
                        ),
                        proc.name(),
                    )
                )
                mem = proc.memory_full_info()
                cpu = proc.cpu_times()
                result.append(
                    {
                        "group": role,
                        "uss": mem.uss,
                        "private": mem.private,
                        "rss": mem.rss,
                        "peak": mem.peak_wset,
                        "cpu": cpu.user + cpu.system,
                        "cycles": cycles(proc.pid),
                    }
                )
        except psutil.NoSuchProcess:
            continue
    return result


def measure(kind, label, ix, rev, exe, desktop, seconds=5, static_banner=False):
    profile = exe.parent / f"profile-{ix}"
    env = prepare(profile, exe.parent, static_banner)
    startup = win32process.STARTUPINFO()
    startup.lpDesktop = "WinSta0\\" + desktop
    startup.dwFlags = win32con.STARTF_USESHOWWINDOW
    startup.wShowWindow = win32con.SW_HIDE
    flags = win32con.CREATE_NEW_CONSOLE if kind == "tui" else 0
    start = time.perf_counter()
    handle, thread, pid, _ = win32process.CreateProcess(
        str(exe), None, None, None, False, flags, env, str(profile), startup
    )
    host = psutil.Process(pid)
    markers = profile / "markers"

    def marks():
        return markers.read_text().splitlines() if markers.exists() else []

    def wait(key):
        def ready():
            if kind == "tui" or key.endswith(".done"):
                return (profile / key).exists()
            return any(m.startswith(f"bench-{key}-") for m in marks())

        end = time.perf_counter() + 40
        while not ready():
            if (
                time.perf_counter() > end
                or win32event.WaitForSingleObject(handle, 0) != win32con.WAIT_TIMEOUT
            ):
                raise RuntimeError(f"{label} failed waiting for {key}")
            time.sleep(0.005)

    def sample(point):
        elapsed = time.perf_counter() - start
        dispatch = {}
        if kind == "tui" and point == "settled":
            nanos, waited = (profile / "startup").read_text().split()
            dispatch = {
                "startup_after_frame_ms": int(nanos) / 1e6,
                "waited_before_startup": waited == "true",
            }
        print(
            json.dumps(
                {
                    "mode": kind,
                    "label": label,
                    "ix": ix,
                    "revision": rev,
                    "binary_bytes": exe.stat().st_size,
                    "static_banner": static_banner,
                    "point": point,
                    "sec": elapsed,
                    "rows": usage(host),
                    "marks": marks(),
                    **dispatch,
                }
            ),
            flush=True,
        )

    try:
        wait("home")
        sample("first")
        time.sleep(2)
        sample("idle")
        time.sleep(seconds)
        sample("settled")
        (profile / "populate").touch()
        wait("populate.done")
        wait("list")
        time.sleep(1.5)
        sample("list")
        if kind == "desktop":
            (profile / "list.sampled").touch()
            wait("back")
            time.sleep(2)
            sample("back")
        for command in ("replace", "release"):
            (profile / command).touch()
            wait(command + ".done")
            if kind == "desktop":
                wait(command)
            time.sleep(2)
            sample(command)
    finally:
        (profile / "stop").touch()
        if win32event.WaitForSingleObject(handle, 12000) == win32con.WAIT_TIMEOUT:
            win32process.TerminateProcess(handle, 1)
            win32event.WaitForSingleObject(handle, 5000)
        handle.Close()
        thread.Close()


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("frontend", choices=["desktop", "tui"])
    parser.add_argument("baseline")
    parser.add_argument("candidate", nargs="?", default="HEAD")
    parser.add_argument("--pairs", type=int, default=5)
    parser.add_argument("--seconds", type=int, default=5, help="Idle CPU sample length")
    parser.add_argument("--static-banner", action="store_true", help="Disable the Home gradient")
    args = parser.parse_args()
    if args.pairs < 1 or args.seconds < 1:
        parser.error("Expected positive counts")
    target = HERE.parents[1] / "target"
    target.mkdir(exist_ok=True)
    work = Path(tempfile.mkdtemp(prefix="comparison-", dir=target))
    print(f"Isolated sources and profiles under {work}", file=sys.stderr)
    builds = {
        label: build(ref, work / label, args.frontend)
        for label, ref in [("base", args.baseline), ("after", args.candidate)]
    }
    desktop = f"spotatui-perf-{os.getpid()}"
    desk = win32service.CreateDesktop(desktop, 0, 0x1FF, None)
    try:
        for i in range(args.pairs):
            for label in builds if i % 2 == 0 else reversed(builds):
                measure(
                    args.frontend, label, i, *builds[label], desktop,
                    args.seconds, args.static_banner,
                )
    finally:
        desk.CloseDesktop()


if __name__ == "__main__":
    main()
