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
    compilerOptions: { module: ts.ModuleKind.CommonJS, target: ts.ScriptTarget.ES2022, jsx: ts.JsxEmit.ReactJSX },
  });
  const exports = {};
  vm.runInNewContext(outputText, { exports, require: (id) => imports[id], ...globals }, { filename: file });
  return exports;
}

const { shownAt } = load("../../../gui/src/connection.ts", { "./store": {}, "./format": {} });
const { upNext } = load("../../../gui/src/libraryModel.ts", { "./i18n": { EN: {} } });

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
    getState = () => ({ expired });
  }
  let expired = false;
  const core = load("core.ts", {
    "@gui/connection": { Connection },
    "../modules/spotatui-core/src/SpotatuiCoreModule": { __esModule: true, default: native },
  });
  assert.equal(starts, 1);
  assert.match((await core.currentAttempt()).error, /unavailable/);
  assert.equal(starts, 1);
  assert.ok((await core.retry()).connection instanceof Connection);
  // A later mount of the root layout gets the retry, not the old failure.
  assert.equal((await core.currentAttempt()).error, null);
  assert.equal(starts, 2);
  expired = true;
  await core.currentAttempt();
  assert.equal(starts, 3);
  assert.deepEqual(codes, ["example", "example"]);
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
      "expo-router": { useIsFocused: () => true, useSegments: () => ["lyrics"] },
      react: {
        useState: (init) => [init(), (next) => values.push(next)],
        useEffect: (effect) => cleanups.push(effect()),
      },
      "react-native": { AppState },
      "@gui/connection": { shownAt },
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

test("opaque screens stop hidden clocks, sheets keep the visible screen running", () => {
  let focused = false, route = "queue", ms = 100;
  const effects = [], values = [];
  let subscriptions = 0;
  const connection = {
    getState: () => ({ position: { ms, at: 0 }, channels: {} }),
    subscribe() {
      subscriptions++;
      return () => { subscriptions--; };
    },
  };
  const player = load("playback.ts", {
    "expo-router": { useIsFocused: () => focused, useSegments: () => [route] },
    react: {
      useState: (init) => [init(), (next) => values.push(next)],
      useEffect: (run) => effects.push(run()),
    },
    "react-native": { AppState: { currentState: "active", addEventListener: () => ({ remove() {} }) } },
    "@gui/connection": { shownAt },
    "@/core-context": { useConnection: () => connection, useCoreSelect: () => false },
  }, { performance: { now: () => 0 } });
  player.useElapsed();
  assert.equal(subscriptions, 0);
  assert.deepEqual(values, []);
  for (route of ["devices", "menu", "now-playing"]) {
    focused = route === "now-playing";
    ms += 4500;
    player.useElapsed();
    assert.equal(subscriptions, 1);
    assert.equal(values.at(-1), ms);
    effects.pop()();
  }
  assert.equal(subscriptions, 0);
});

test("the track menu offers editable playlists in library order, including collaborative entries", () => {
  const destinations = [];
  let library;
  const { useTrackMenu } = load("trackMenu.ts", {
    "react-native": {},
    "@/collections": {},
    "@/core-context": {
      useChannel: (name) => (name === "library" ? library : undefined),
      useSend: () => () => {},
    },
    "@gui/trackMenuModel": {
      trackMenu(_track, _liked, playlists) {
        destinations.push(Array.from(playlists, (playlist) => playlist.uri));
        return [];
      },
    },
    "@/menu": { openMenu() {} },
  });
  const track = { name: "One", artists: [] };
  useTrackMenu().open(track);
  library = {
    spotify: [{ uri: "a" }, { uri: "b" }, { uri: "c", collaborative: true }],
    editable: ["c", "a", "missing", "a"],
  };
  useTrackMenu(true).open(track);
  assert.deepEqual(destinations, [[], ["a", "c"]]);
});

test("the Library passes through each channel list and keeps Liked Songs above only the playlists", () => {
  const library = {
    spotify: [{ name: "One", owner: "Me", uri: "list" }],
    saved_albums: [{ name: "Two", artists: [{ name: "Band" }], uri: "album" }],
    saved_albums_has_more: true,
    followed_artists: [{ name: "Three", uri: "artist" }],
    saved_shows: [{ name: "Four", publisher: "Studio", uri: "show" }],
    saved_shows_has_more: true,
  };
  const sent = [];
  let filter;
  const jsx = (type, props) => ({ type, props });
  const { default: Library } = load("app/(tabs)/library.tsx", {
    "react/jsx-runtime": { jsx, jsxs: jsx },
    react: { useState: () => [filter, () => {}] },
    "react-native": { FlatList: "FlatList", StyleSheet: { create: (rules) => rules } },
    "react-native-safe-area-context": { useSafeAreaInsets: () => ({ top: 0 }) },
    "@gui/libraryModel": { songCount: (count) => count + " songs" },
    "@/collections": { openCollection: (_kind, id) => sent.push(id) },
    "@/components/Backdrop": {},
    "@/components/BottomShade": {},
    "@/components/Controls": {},
    "@/components/MiniPlayer": { TAB_SCREEN_SPACE: 0 },
    "@/components/TrackRow": {},
    "@/core-context": {
      useChannel: (name) => name === "library" && library,
      useCoreSelect: (select) => select({ channels: { liked: { payload: { total: 70 } } } }),
      useSend: () => (action) => sent.push(action.LoadMore),
    },
    "@/playback": { usePlayback: () => ({ item: null }), usePlayContext: () => (uri) => sent.push(uri) },
    "@/terminal/kit": {},
    "@/terminal/term": { useTerminal: () => null },
    "@/theme": { colors: {}, type: {} },
    "@/useVisitedTab": { useVisitedTab: () => true },
  });
  const list = (name) => {
    filter = name;
    const screen = Library().type();
    return screen.props.children.find((child) => child.type === "FlatList").props;
  };
  const playlists = list("Playlists");
  assert.equal(playlists.ListHeaderComponent.props.subtitle, "Playlist · 70 songs");
  playlists.ListHeaderComponent.props.onPress();
  assert.equal(playlists.ListEmptyComponent, null);
  for (const [tab, rows, subtitle] of [
    ["Playlists", library.spotify, "Playlist · Me"],
    ["Albums", library.saved_albums, "Album · Band"],
    ["Artists", library.followed_artists, "Artist"],
    ["Podcasts", library.saved_shows, "Podcast · Studio"],
  ]) {
    const props = list(tab);
    assert.equal(props.data, rows);
    if (tab !== "Playlists") assert.equal(props.ListHeaderComponent, null);
    const row = props.renderItem({ item: rows[0], index: 0 });
    assert.equal(row.props.subtitle, subtitle);
    row.props.onPress();
    props.onEndReached();
  }
  assert.deepEqual(sent, ["liked", "list", "album", "SavedAlbums", "artist", "show", "SavedShows"]);
});

test("virtual queue keeps native positions across duplicate URIs and leaves Spotify rows read-only", () => {
  const song = { uri: "spotify:track:abc", name: "One", artists: ["Band"] };
  const rows = [song, { ...song, uri: null }, song];
  const queue = {
    native: rows, now: song,
    spotify: { items: [{ track: null }, { track: song }] },
  };
  const sent = [];
  const jsx = (type, props) => ({ type, props });
  let spotify = true;
  const { useQueue } = load("useNowPlaying.ts", {
    "expo-router": { useIsFocused: () => true },
    react: { useEffect: (run) => run() },
    "@gui/libraryModel": { upNext },
    "@/collections": {},
    "@/core-context": { useChannel: () => queue, useSend: () => (action) => sent.push(action) },
    "@/menu": {},
    "@/playback": { usePlayback: () => ({ item: song }), isSpotify: () => spotify },
  });
  const { default: Queue } = load("app/queue.tsx", {
    "react/jsx-runtime": { jsx, jsxs: jsx },
    "react-native": { SectionList: "SectionList", StyleSheet: { create: (rules) => rules } },
    "react-native-safe-area-context": { useSafeAreaInsets: () => ({ top: 0, bottom: 0 }) },
    "@/components/Backdrop": {},
    "@/components/Controls": {},
    "@/components/Icon": {},
    "@/components/TrackRow": {},
    "@/terminal/kit": {},
    "@/terminal/Playbar": {},
    "@/terminal/term": { useTerminal: () => null },
    "@/useNowPlaying": { useQueue },
    "@/theme": { colors: {}, fonts: {}, type: {}, TOUCH: 44 },
  });
  const list = () => Queue().props.children.find((child) => child.type === "SectionList").props;
  const props = list();
  const [native, next] = props.sections;
  assert.equal(native.data, rows);
  assert.equal(next.data.length, 1);
  assert.equal(next.data[0], song);
  const row = (section, index) => props.renderItem({ item: section.data[index], index, section }).props;
  assert.equal(row(next, 0).onPress, undefined);
  assert.equal(row(native, 1).onPress, undefined);
  const last = row(native, 2);
  last.onPress();
  last.children.props.onPress();
  props.renderSectionHeader({ section: native }).props.children[1].props.onPress();
  assert.equal(JSON.stringify(sent), JSON.stringify([
    "RefreshQueue",
    { PlayQueueItem: { uri: song.uri, position: 2 } },
    { RemoveFromQueue: { uri: song.uri, position: 2 } },
    "ClearQueue",
  ]));
  spotify = false;
  assert.equal(list().sections.length, 1);
  queue.native = [];
  assert.equal(list().sections.length, 0);
  assert.ok(list().ListHeaderComponent);
});
