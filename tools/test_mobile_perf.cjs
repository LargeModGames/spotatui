// Run with node --test tools/test_mobile_perf.cjs after npm ci in mobile/app.
const assert = require("node:assert/strict");
const { readFileSync } = require("node:fs");
const { join } = require("node:path");
const test = require("node:test");
const vm = require("node:vm");
const ts = require("../mobile/app/node_modules/typescript");

// Evaluate the app modules with deterministic substitutes for native services.
function load(file, imports, globals) {
  const source = readFileSync(join(__dirname, "../mobile/app/src", file), "utf8");
  const { outputText } = ts.transpileModule(source, {
    compilerOptions: { module: ts.ModuleKind.CommonJS, target: ts.ScriptTarget.ES2022 },
  });
  const exports = {};
  vm.runInNewContext(outputText, { exports, require: (id) => imports[id], ...globals }, { filename: file });
  return exports;
}

test("startup begins before mount and preserves an early failure for retry", async () => {
  let starts = 0;
  const codes = [];
  const native = {
    async start() {
      if (++starts === 1) throw Error("unavailable");
      return "http://127.0.0.1:2345/#code=example";
    },
    getItem: () => null,
    setItem() {},
  };
  class Connection {
    constructor(code) {
      codes.push(code);
    }
    start() {}
  }
  const core = load("core.ts", {
    "@gui/connection": { Connection },
    "../modules/spotatui-core/src/SpotatuiCoreModule": { __esModule: true, default: native },
  });
  assert.equal(starts, 1);
  assert.match((await core.initialConnection).error, /unavailable/);
  assert.equal(starts, 1);
  assert.ok((await core.connect()).connection instanceof Connection);
  assert.deepEqual(codes, ["example"]);
});

for (const playing of [true, false]) {
  test(`progress readers detach and catch up on foreground, playing=${playing}`, () => {
    const listeners = new Set();
    const subscriptions = new Set();
    const intervals = new Set();
    const cleanups = [];
    const values = [];
    let ms = 100;
    const connection = {
      getState: () => ({
        position: { ms, at: 0 },
        channels: { playback: { payload: { item: { is_playing: playing } } } },
      }),
      subscribe(read) {
        subscriptions.add(read);
        return () => subscriptions.delete(read);
      },
    };
    const AppState = {
      currentState: "active",
      addEventListener(_, change) {
        listeners.add(change);
        return { remove: () => listeners.delete(change) };
      },
    };
    const player = load("playback.ts", {
      react: {
        useState: (init) => [init(), (next) => values.push(next)],
        useEffect: (effect) => cleanups.push(effect()),
      },
      "react-native": { AppState },
      "@/core-context": {
        useConnection: () => connection,
        useCoreSelect: (select) => select(connection.getState()),
      },
    }, {
      performance: { now: () => 0 },
      setInterval: (read) => { intervals.add(read); return read; },
      clearInterval: (read) => intervals.delete(read),
    });
    player.useElapsed();
    player.useElapsed();
    const change = (state) => listeners.forEach((listener) => listener(state));
    assert.equal(intervals.size, playing ? 1 : 0);
    change("background");
    assert.equal(intervals.size + subscriptions.size, 0);
    ms = 42000;
    change("active");
    change("active");
    assert.deepEqual(values, [100, 100, ms, ms]);
    assert.equal(subscriptions.size, 2);
    assert.equal(intervals.size, playing ? 1 : 0);
    cleanups.forEach((cleanup) => cleanup());
    assert.equal(intervals.size + subscriptions.size + listeners.size, 0);
  });
}

test("the track menu offers editable playlists in library order, including collaborative entries", () => {
  const destinations = [];
  const { openTrackMenu } = load("trackMenu.ts", {
    "expo-router": {},
    "react-native": {},
    "@gui/trackMenuModel": {
      trackMenu(_track, _liked, playlists) {
        destinations.push(Array.from(playlists, (playlist) => playlist.uri));
        return [];
      },
    },
    "@/menu": { openMenu() {} },
  });
  const track = { name: "One", artists: [] };
  openTrackMenu(track, false, undefined, () => {});
  openTrackMenu(
    track,
    true,
    {
      spotify: [{ uri: "a" }, { uri: "b" }, { uri: "c", collaborative: true }],
      editable: ["c", "a", "missing", "a"],
    },
    () => {},
  );
  assert.deepEqual(destinations, [[], ["a", "c"]]);
});
