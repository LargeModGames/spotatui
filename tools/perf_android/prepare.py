"""Create a signed-out, instrumented Android project under target/. Run at the repo root."""

import argparse
import io
import json
import subprocess
import zipfile
from pathlib import Path


def edit(path, replacements):
    source = path.read_text(encoding="utf-8")
    for anchor, code in replacements:
        if source.count(anchor) != 1:
            raise ValueError(f"{path} expected one occurrence of {anchor!r}")
        source = source.replace(anchor, code)
    path.write_text(source, encoding="utf-8")


def prepare(role, ref):
    rev = subprocess.check_output(
        ["git", "rev-parse", "--verify", "--end-of-options", ref + "^{commit}"],
        text=True,
    ).strip()
    root = Path("target") / ("perf" + role)
    root.mkdir(parents=True, exist_ok=False)
    archive = subprocess.check_output([
        "git", "archive", "--format=zip", rev, "Cargo.toml", "Cargo.lock", "src",
        "build.rs", "assets", "gui", "mobile", "CHANGELOG.md", "announcements.json",
        "README.md",
    ])
    with zipfile.ZipFile(io.BytesIO(archive)) as files:
        files.extractall(root)
    app = root / "mobile/app"
    config = app / "app.json"
    data = json.loads(config.read_text(encoding="utf-8"))
    expo = data["expo"]
    expo["name"] = "Spot benchmark " + role
    expo["slug"] = expo["scheme"] = "spotbench" + role
    expo["android"]["package"] = "com.largemodgames.spotatui.perf" + role
    expo["android"]["allowBackup"] = False
    config.write_text(json.dumps(data, indent=2), encoding="utf-8")

    # Reuse the Windows fixture's data, without the file-based control loop.
    fixture = Path("tools/perf_windows/library.rs").read_text(encoding="utf-8")
    code = fixture[:fixture.index("    for (command")] + '''    if std::path::PathBuf::from(std::env::var_os("XDG_STATE_HOME").unwrap()).join("bench-library").exists() {
      tokio::time::sleep(std::time::Duration::from_secs(3)).await;
      let size = 20_000usize;
''' + fixture[fixture.index("      let mut app"):fixture.index('      #[cfg(feature = "tui")]')] + '''      app.note_display_changes();
    }
  });
}
'''
    before = "  boot_done.send_replace(Some(Arc::clone(&app)));"
    edit(root / "src/runtime/gui.rs", [(before, code + before)])
    news = json.loads((root / "announcements.json").read_text(encoding="utf-8"))
    seen = [item["id"] for item in news["announcements"]]
    module = app / "modules/spotatui-core"
    kt = module / "android/src/main/java/expo/modules/spotatuicore"
    package = kt / "SpotatuiCorePackage.kt"
    edit(package, [
        ("val app = activity.applicationContext", '''val app = activity.applicationContext
        Bench.library = activity.intent?.getBooleanExtra("bench_library", false) == true
        Bench.mark("activity")
        Bench.ready.countDown()'''),
        ("runCatching { startCore(app) }", 'runCatching { startCore(app); Bench.mark("listener") }'),
    ])
    with package.open("a", encoding="utf-8") as file:
        file.write('''
internal object Bench {
  val ready = java.util.concurrent.CountDownLatch(1)
  @Volatile var library = false
  fun mark(stage: String) {
    android.util.Log.i("SpotPerf", stage + " " + (android.os.SystemClock.elapsedRealtime() - android.os.Process.getStartElapsedRealtime()))
  }
  @Synchronized fun prepare(context: Context) {
    // Both the JS module and the activity start the core on worker threads.
    check(ready.await(10, java.util.concurrent.TimeUnit.SECONDS))
    val marker = java.io.File(context.filesDir, "state/bench-library")
    marker.parentFile!!.mkdirs()
    if (library) marker.createNewFile() else marker.delete()
    val config = java.io.File(context.filesDir, "config/spotatui/config.yml")
    val state = java.io.File(context.filesDir, "state/spotatui/state.yml")
    if (!config.exists()) {
      config.parentFile!!.mkdirs()
      config.writeText("""behavior:
  enable_media_keys: false
  enable_discord_rpc: false
  disable_auto_update: true
  enable_global_song_count: false
  language: en
""")
    }
    if (!state.exists()) {
      state.parentFile!!.mkdirs()
      state.writeText("""first_run_complete: true
volume_percent: 36
seen_announcement_ids: ''' + json.dumps(seen) + '''
""")
    }
  }
}
''')
    edit(kt / "SpotatuiCoreModule.kt", [
        ("  SpotatuiMedia.context = context.applicationContext",
         "  Bench.prepare(context)\n  SpotatuiMedia.context = context.applicationContext"),
        ('    Name("SpotatuiCore")', '''    Name("SpotatuiCore")
    Function("bench") { stage: String ->
      Bench.mark(stage)
      if (stage == "layoutHome") appContext.currentActivity?.let { a -> a.runOnUiThread {
        val decor = a.window.decorView
        if (android.os.Build.VERSION.SDK_INT >= 29) {
          decor.viewTreeObserver.registerFrameCommitCallback {
            Bench.mark("frameHome")
            a.reportFullyDrawn()
          }
          decor.invalidate()
        }
      } }
      Bench.library
    }'''),
    ])
    edit(module / "src/SpotatuiCoreModule.ts", [
        ("  start():", "  bench(stage: string): boolean;\n  start():"),
    ])
    edit(app / "src/core.ts", [
        ("  const url = await SpotatuiCore.start();", '''  SpotatuiCore.bench("connect");
  const url = await SpotatuiCore.start();
  SpotatuiCore.bench("readyURL");'''),
        ("      socket.onmessage = (event) => handlers.message(String(event.data));",
         '''      socket.onmessage = (event) => {
        const data = String(event.data);
        if(data.length > 2000000) SpotatuiCore.bench("bigStart");
        handlers.message(data);
        if(data.startsWith('{"kind":"hello"')) SpotatuiCore.bench("hello");
        if(data.startsWith('{"kind":"route"')) SpotatuiCore.bench("route");
        if(data.length > 2000000) SpotatuiCore.bench("bigEnd");
      };'''),
    ])
    probe = "import Bench from '../../../modules/spotatui-core/src/SpotatuiCoreModule';\n"
    home = "export default function HomeScreen() {"
    edit(app / "src/app/(tabs)/index.tsx", [
        (home, probe + home + '''
  const full = useCoreSelect(state=>!!(state.booted && state.channels.settings && state.channels.library));
  const measured=useRef(false);
  useEffect(()=>{
    if (measured.current || !full) return;
    measured.current=true;
    requestAnimationFrame(()=> requestAnimationFrame(()=>{
      if(Bench.bench("home")) setTimeout(()=>router.push({pathname:'/playlist/[id]',params:{id:'liked'}}),500);
    }));
  },[full]);'''),
        ("<View style={styles.screen}>",
         '<View style={styles.screen} onLayout={()=>Bench.bench("layoutHome")}>'),
    ])
    playlist = "export default function PlaylistScreen() {"
    edit(app / "src/app/playlist/[id].tsx", [
        (playlist, probe + playlist),
        ("    send(liked ?", '    if (liked && Bench.bench("playlist")) return;\n    send(liked ?'),
        ("  const reordered =", '''  useEffect(()=>{
    if (rows.length === 20000) requestAnimationFrame(()=>requestAnimationFrame(()=>Bench.bench("list")));
  },[rows.length]);
  const reordered ='''),
    ])
    print(f"{rev} prepared in {root} as {expo['android']['package']}")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("role", choices=("base", "after"))
    parser.add_argument("revision")
    args = parser.parse_args()
    prepare(args.role, args.revision)
