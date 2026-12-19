import strings from "./bindings/strings.json";
import { describe, expect, it, vi } from "vitest";
import { DEFAULT_LOOK } from "../e2e/fixtures";
import {
  Connection,
  likedIndex,
  positionAfterChannel,
  positionAfterTick,
  showsOnboarding,
  takeLaunchCode,
  type Handlers,
  type State,
} from "./connection";

function harness(code: string | null, stored: Record<string, string> = {}) {
  const sockets: { protocol: string; handlers: Handlers; sent: string[] }[] =
    [];
  const storage = new Map(Object.entries(stored));
  const retries: (() => void)[] = [];
  const connection = new Connection(
    code,
    (protocol, handlers) => {
      const socket = { protocol, handlers, sent: [] as string[] };
      sockets.push(socket);
      return { send: (text: string) => socket.sent.push(text) };
    },
    {
      getItem: (key) => storage.get(key) ?? null,
      setItem: (key, value) => {
        storage.set(key, value);
      },
    },
    (retry) => {
      retries.push(retry);
    },
    () => 42,
  );
  connection.start();
  return { connection, sockets, storage, retries };
}

const hello = (token: string | null) =>
  JSON.stringify({
    kind: "hello",
    payload: {
      version: "0",
      token,
      revisions: {},
      window: false,
      language: "en",
      strings: strings.EN,
    },
  });

describe("Connection", () => {
  it.runIf(import.meta.env.VITE_PERF)(
    "benchmarks incoming bridge messages",
    () => {
      const { connection, sockets } = harness("abc");
      const receive = sockets[0].handlers.message;
      receive(hello("t1"));
      let updates = 0;
      connection.subscribe(() => updates++);
      const tick = JSON.stringify({ kind: "tick", payload: 12000 });
      for (let i = 0; i < 240; i++) receive(tick);
      console.log("paused updates", updates);
      const tracks = Array.from({ length: 20000 }, (_, i) => ({
        uri: `spotify:track:${i}`,
        name: `Track ${i}`,
        artists: ["Test artist"],
        artist_refs: [{ name: "Test artist", id: "artist" }],
        album: "Album",
        image_url: `https://i.scdn.co/image/${i}`,
        duration_ms: 180000,
      }));
      const table = JSON.stringify({
        kind: "track_table",
        rev: 1,
        payload: { tracks },
      });
      for (let i = 0; i < 3; i++) receive(table);
      const times = Array.from({ length: 31 }, () => {
        const start = performance.now();
        receive(table);
        return performance.now() - start;
      });
      console.log("receive ms", JSON.stringify(times));
      times.sort((a, b) => a - b);
      console.log("receive median", times[15], "p95", times[29]);
      expect(
        connection.getState().channels.track_table?.payload.tracks,
      ).toHaveLength(20000);
    },
  );

  it("drops an action sent before the hello", () => {
    const { connection, sockets } = harness("abc");
    connection.send({ type: "quit" });
    expect(sockets[0].sent).toEqual([]);
    sockets[0].handlers.message(hello("t1"));
    connection.send({ type: "quit" });
    expect(sockets[0].sent).toEqual([JSON.stringify({ type: "quit" })]);
  });

  it("keeps the last layout sent while disconnected and sends it after the next hello", () => {
    const { connection, sockets, retries } = harness("abc");
    sockets[0].handlers.message(hello("t1"));
    sockets[0].handlers.close();
    connection.send({ type: "pane_layout", layout: null });
    connection.send({ type: "quit" });
    const layout = { tree: "main" as const, floating: [], bars: [] };
    connection.send({ type: "pane_layout", layout });
    retries[0]();
    expect(sockets[1].sent).toEqual([]);
    sockets[1].handlers.message(hello("t1"));
    expect(sockets[1].sent).toEqual([
      JSON.stringify({ type: "pane_layout", layout }),
    ]);
  });

  it("connects with the launch code and keeps the token from hello", () => {
    const { connection, sockets, storage } = harness("abc");
    sockets[0].handlers.message(hello("t1"));
    expect(sockets[0].protocol).toBe("spotatui.code.abc");
    expect(storage.get("spotatui.token")).toBe("t1");
    expect(connection.getState().connected).toBe(true);
  });

  it("reconnects with the stored token and never reuses the code", () => {
    const { sockets, retries } = harness("abc");
    sockets[0].handlers.message(hello("t1"));
    sockets[0].handlers.close();
    retries[0]();
    expect(sockets[1].protocol).toBe("spotatui.token.t1");
  });

  it("a reload without a code connects with the stored token", () => {
    const { sockets } = harness(null, { "spotatui.token": "t0" });
    expect(sockets[0].protocol).toBe("spotatui.token.t0");
  });

  it("a close before hello leaves the page expired without a retry", () => {
    const { connection, sockets, retries } = harness("abc");
    sockets[0].handlers.close();
    expect(retries).toHaveLength(0);
    expect(connection.getState().expired).toBe(true);
  });

  it("a launch with neither a code nor a token is expired at once", () => {
    const { connection, sockets } = harness(null);
    expect(sockets).toHaveLength(0);
    expect(connection.getState().expired).toBe(true);
  });

  it("a refused token after a drop leaves the page expired", () => {
    const { connection, sockets, retries } = harness("abc");
    sockets[0].handlers.message(hello("t1"));
    sockets[0].handlers.close();
    retries[0]();
    sockets[1].handlers.close();
    expect(retries).toHaveLength(1);
    expect(connection.getState().expired).toBe(true);
  });

  it("a resumed connection keeps the store and stays booted", () => {
    const { connection, sockets, retries } = harness("abc");
    sockets[0].handlers.message(hello("t1"));
    sockets[0].handlers.message(
      JSON.stringify({ kind: "route", rev: 5, payload: "queue" }),
    );
    sockets[0].handlers.close();
    retries[0]();
    sockets[1].handlers.message(hello(null));
    const state = connection.getState();
    expect(state.booted).toBe(true);
    expect(state.channels.route?.payload).toBe("queue");
  });

  it("keeps the running version from hello", () => {
    const { connection, sockets } = harness("abc");
    expect(connection.getState().version).toBeNull();
    sockets[0].handlers.message(hello("t1"));
    expect(connection.getState().version).toBe("0");
  });

  it("receives the preboot table in Hello and ignores stale language revisions", () => {
    const { connection, sockets } = harness("abc");
    const receive = (message: object) =>
      sockets[0].handlers.message(JSON.stringify(message));
    receive({
      kind: "hello",
      payload: {
        ...JSON.parse(hello("t1")).payload,
        window: true,
        language: "zh-Hant",
        strings: strings.ZH_HANT,
      },
    });
    expect(connection.getState().window).toBe(true);
    expect(connection.getState().booted).toBe(false);
    expect(
      connection.getState().localization?.strings.gui.continue_button,
    ).toBe("繼續");
    receive({
      kind: "settings",
      rev: 3,
      payload: {
        language: "zh-Hans",
        strings: strings.ZH_HANS,
        rows: [],
        visualizer: DEFAULT_LOOK,
      },
    });
    receive({
      kind: "settings",
      rev: 2,
      payload: {
        language: "en",
        strings: strings.EN,
        rows: [],
        visualizer: DEFAULT_LOOK,
      },
    });
    const active = connection.getState().localization;
    expect(active?.language).toBe("zh-Hans");
    expect(active?.strings.gui.settings).toBe("设置");
    receive({
      kind: "settings",
      rev: 4,
      payload: {
        language: "zh-Hans",
        strings: null,
        rows: [],
        visualizer: DEFAULT_LOOK,
      },
    });
    expect(connection.getState().localization).toBe(active);
  });

  it("the first route message marks the app booted", () => {
    const { connection, sockets } = harness("abc");
    sockets[0].handlers.message(hello("t1"));
    expect(connection.getState().booted).toBe(false);
    sockets[0].handlers.message(
      JSON.stringify({ kind: "route", rev: 1, payload: "home" }),
    );
    expect(connection.getState().booted).toBe(true);
  });

  it("an onboarding message replaces the questions on show", () => {
    const { connection, sockets } = harness("abc");
    const view = { transcript: "Hi\n", pending: null };
    sockets[0].handlers.message(
      JSON.stringify({ kind: "onboarding", payload: view }),
    );
    expect(connection.getState().onboarding).toEqual(view);
  });

  it("a tick records the position and when it arrived", () => {
    const { connection, sockets } = harness("abc");
    sockets[0].handlers.message(hello("t1"));
    sockets[0].handlers.message(
      JSON.stringify({ kind: "tick", payload: 1234 }),
    );
    expect(connection.getState().position).toEqual({ ms: 1234, at: 42 });
  });

  it("only wakes a paused reader for a new position, including a stale clock", () => {
    const { connection, sockets } = harness("abc");
    const receive = sockets[0].handlers.message;
    receive(hello("t1"));
    const rendered = vi.fn();
    connection.subscribe(rendered);
    const tick = (payload: number | null) =>
      receive(JSON.stringify({ kind: "tick", payload }));
    tick(1000);
    tick(1000);
    expect(rendered).toHaveBeenCalledTimes(1);
    tick(999);
    expect(connection.getState().position?.ms).toBe(999);
    tick(null);
    tick(null);
    expect(rendered).toHaveBeenCalledTimes(3);
    receive(
      JSON.stringify({
        kind: "playback",
        rev: 1,
        payload: { item: { uri: "spotify:track:x", is_playing: true } },
      }),
    );
    tick(999);
    tick(999);
    expect(rendered).toHaveBeenCalledTimes(6);
  });

  it("still resolves escaped private cover references", () => {
    const { connection, sockets } = harness("abc");
    const receive = sockets[0].handlers.message;
    receive(hello("t1"));
    receive(
      '{"kind":"track_table","rev":1,"payload":{"tracks":[{"image_url":"subsonic-\\u0063over:42"}]}}',
    );
    expect(
      connection.getState().channels.track_table?.payload.tracks[0].image_url,
    ).toBe("/cover?uri=subsonic-cover%3A42&t=t1");
  });

  it("a new item after a blank playback update starts at zero", () => {
    const { connection, sockets } = harness("abc");
    const playback = (rev: number, uri: string | null) =>
      JSON.stringify({
        kind: "playback",
        rev,
        payload: {
          item: uri === null ? null : { uri, is_playing: false },
          volume: 50,
          device: null,
          liked: false,
        },
      });
    sockets[0].handlers.message(hello("t1"));
    sockets[0].handlers.message(playback(1, "spotify:track:a"));
    sockets[0].handlers.message(
      JSON.stringify({ kind: "tick", payload: 103_000 }),
    );
    sockets[0].handlers.message(playback(2, null));
    expect(connection.getState().position).toEqual({ ms: 103_000, at: 42 });
    sockets[0].handlers.message(playback(3, "spotify:track:b"));
    expect(connection.getState().position).toEqual({ ms: 0, at: 42 });
  });

  it("a Subsonic item gets its cover from the server's /cover", () => {
    const { connection, sockets } = harness("abc");
    const playback = (uri: string, image_url: string | null) =>
      JSON.stringify({
        kind: "playback",
        rev: 1,
        payload: {
          item: { uri, image_url, is_playing: true },
          volume: 50,
          device: null,
          liked: false,
        },
      });
    sockets[0].handlers.message(hello("t1"));
    sockets[0].handlers.message(playback("subsonic:track:7", null));
    expect(
      connection.getState().channels.playback?.payload.item?.image_url,
    ).toBe("/cover?uri=subsonic%3Atrack%3A7&t=t1");
    sockets[0].handlers.message(playback("spotify:track:a", null));
    expect(
      connection.getState().channels.playback?.payload.item?.image_url,
    ).toBeNull();
  });

  it("an action goes out as a typed client message", () => {
    const { connection, sockets } = harness("abc");
    sockets[0].handlers.message(hello("t1"));
    connection.send({ type: "action", action: "TogglePlayback" });
    expect(sockets[0].sent).toEqual([
      '{"type":"action","action":"TogglePlayback"}',
    ]);
  });

  it("resolves nested list cover references with the session token", () => {
    const { connection, sockets } = harness("abc");
    sockets[0].handlers.message(hello("session token"));
    const row = { uri: "subsonic:track:1", image_url: "subsonic-cover:42" };
    const publicRow = { image_url: "https://i.scdn.co/image/album" };
    const payloads = {
      search: { tracks: [row], albums: [{ tracks: [row] }] },
      queue: { native: [row], now: row, spotify: { items: [{ track: row }] } },
      album: { album: { tracks: [row] } },
      track_table: { tracks: [row, publicRow] },
      artist: { page: { top_tracks: [row], albums: [{ tracks: [row] }] } },
      library: { subsonic: [row] },
    };
    for (const [kind, payload] of Object.entries(payloads)) {
      sockets[0].handlers.message(JSON.stringify({ kind, rev: 1, payload }));
    }
    const text = JSON.stringify(connection.getState().channels);
    expect(text).not.toContain('"image_url":"subsonic-cover:');
    expect(text).toContain("/cover?uri=subsonic-cover%3A42&t=session%20token");
    expect(
      connection.getState().channels.track_table?.payload.tracks[1].image_url,
    ).toBe(publicRow.image_url);
    expect(connection.getState().channels.queue?.payload.now?.image_url).toBe(
      "/cover?uri=subsonic-cover%3A42&t=session%20token",
    );
  });

  it("does not load a private list cover before it has a session token", () => {
    const { connection, sockets } = harness("abc");
    sockets[0].handlers.message(
      JSON.stringify({
        kind: "search",
        rev: 1,
        payload: { tracks: [{ image_url: "subsonic-cover:1" }] },
      }),
    );
    expect(
      connection.getState().channels.search?.payload.tracks[0].image_url,
    ).toBeNull();
  });
});

describe("positionAfterTick", () => {
  const anchor = { ms: 10_000, at: 0 };

  it("holds the shown position when a tick lands a little behind it", () => {
    expect(positionAfterTick(anchor, 10_800, true, 1_000)).toEqual({
      ms: 11_000,
      at: 1_200,
    });
  });

  it("takes a tick ahead of the shown position or a jump back as it is", () => {
    expect(positionAfterTick(anchor, 11_300, true, 1_000)).toEqual({
      ms: 11_300,
      at: 1_000,
    });
    expect(positionAfterTick(anchor, 5_000, true, 1_000)).toEqual({
      ms: 5_000,
      at: 1_000,
    });
  });

  it("takes a paused tick as it is, so a small seek while paused shows", () => {
    expect(positionAfterTick(anchor, 9_900, false, 1_000)).toEqual({
      ms: 9_900,
      at: 1_000,
    });
  });
});

describe("positionAfterChannel", () => {
  const song = (playing: boolean) => ({ uri: "spotify:track:a", playing });

  it("a pause freezes the position where it shows", () => {
    expect(
      positionAfterChannel({ ms: 10_000, at: 0 }, song(true), song(false), 200),
    ).toEqual({ ms: 10_200, at: 200 });
  });

  it("a resume counts on from the paused position from now", () => {
    expect(
      positionAfterChannel(
        { ms: 10_200, at: 200 },
        song(false),
        song(true),
        5_000,
      ),
    ).toEqual({ ms: 10_200, at: 5_000 });
  });

  it("a new item starts at zero instead of the last item's position", () => {
    expect(
      positionAfterChannel(
        { ms: 103_000, at: 0 },
        song(true),
        { uri: "spotify:track:b", playing: true },
        200,
      ),
    ).toEqual({ ms: 0, at: 200 });
  });

  it("an item that comes back after a blank update keeps its position", () => {
    const anchor = { ms: 10_000, at: 0 };
    expect(
      positionAfterChannel(
        anchor,
        { uri: null, playing: true },
        song(true),
        200,
      ),
    ).toBe(anchor);
  });

  it("an update that changes neither keeps the anchor", () => {
    const anchor = { ms: 10_000, at: 0 };
    expect(positionAfterChannel(anchor, song(true), song(true), 200)).toBe(
      anchor,
    );
  });
});

describe("takeLaunchCode", () => {
  it("reads the code from the fragment and removes it from the address bar", () => {
    const replaceState = vi.fn();
    expect(
      takeLaunchCode({ hash: "#code=xyz", pathname: "/" }, { replaceState }),
    ).toBe("xyz");
    expect(replaceState).toHaveBeenCalledWith(null, "", "/");
  });
});

describe("showsOnboarding", () => {
  const base: State = {
    localization: null,
    connected: true,
    expired: false,
    channels: {},
    position: null,
    booted: false,
    onboarding: null,
    version: null,
    window: false,
    welcome: null,
    changelog: null,
  };
  const view = { transcript: "", pending: null };

  it("shows the questions until the app has booted", () => {
    expect(showsOnboarding({ ...base, onboarding: view })).toBe(true);
  });

  it("hands over to the player once the app has booted", () => {
    expect(showsOnboarding({ ...base, onboarding: view, booted: true })).toBe(
      false,
    );
  });

  it("shows a question asked after boot", () => {
    const pending = {
      seq: 3,
      ask: { kind: "Line" as const, prompt: "?", masked: false },
    };
    expect(
      showsOnboarding({
        ...base,
        onboarding: { transcript: "", pending },
        booted: true,
      }),
    ).toBe(true);
  });

  it("shows nothing before the first onboarding message", () => {
    expect(showsOnboarding(base)).toBe(false);
  });
});

describe("watchVisualizer", () => {
  const ask = (on: boolean) => JSON.stringify({ type: "visualizer", on });
  const frame = JSON.stringify({
    kind: "visualizer",
    payload: { levels: [255], wave: [] },
  });

  it("asks for frames with the first listener and stops with the last", () => {
    const { connection, sockets } = harness("abc");
    sockets[0].handlers.message(hello("t1"));

    const first = connection.watchVisualizer(() => {});
    const second = connection.watchVisualizer(() => {});
    first();
    expect(sockets[0].sent).toEqual([ask(true)]);
    second();
    expect(sockets[0].sent).toEqual([ask(true), ask(false)]);
  });

  it("asks again on every new socket, which starts without the ask", () => {
    const { connection, sockets, retries } = harness("abc");
    connection.watchVisualizer(() => {});
    sockets[0].handlers.message(hello("t1"));
    sockets[0].handlers.close();
    retries[0]();
    sockets[1].handlers.message(hello("t1"));

    expect(sockets[0].sent).toEqual([ask(true)]);
    expect(sockets[1].sent).toEqual([ask(true)]);
  });

  it("hands frames to the listeners and leaves the state alone", () => {
    const { connection, sockets } = harness("abc");
    sockets[0].handlers.message(hello("t1"));
    const listener = vi.fn();
    const rendered = vi.fn();
    connection.watchVisualizer(listener);
    connection.subscribe(rendered);
    const state = connection.getState();

    sockets[0].handlers.message(frame);

    expect(listener).toHaveBeenCalledWith({
      payload: { levels: [255], wave: [] },
      at: 42,
    });
    expect(rendered).not.toHaveBeenCalled();
    expect(connection.getState()).toBe(state);
  });
});

describe("paged Liked Songs", () => {
  it("applies liked IDs once and recovers after a missing revision or a removal", () => {
    const { connection, sockets } = harness("abc");
    const receive = sockets[0].handlers.message;
    receive(hello("t1"));
    const marks = (rev: number, payload: string[], since?: number) =>
      receive(JSON.stringify({ kind: "liked_marks", rev, payload, since }));
    const ids = () => connection.getState().channels.liked_marks!.payload;
    marks(3, ["b"]);
    const first = ids();
    const beforeAppend = likedIndex(first);
    marks(4, ["a", "c"], 3);
    const afterAppend = likedIndex(ids());
    expect(beforeAppend.has("a")).toBe(false);
    expect(beforeAppend.has("b")).toBe(true);
    expect(afterAppend.has("a")).toBe(true);
    expect(afterAppend.has("b")).toBe(true);
    marks(4, ["a", "c"], 3);
    expect(first).toEqual(["b"]);
    expect(ids()).toEqual(["b", "a", "c"]);
    expect(connection.getState().channels.liked_marks!.since).toBeUndefined();
    marks(6, ["e"], 5);
    expect(ids()).toEqual(["b", "a", "c"]);
    expect(sockets[0].sent).toEqual([
      JSON.stringify({ type: "refresh_liked_marks" }),
    ]);
    marks(6, ["a", "b", "c", "d", "e"]);
    marks(5, ["d"], 4);
    expect(ids()).toEqual(["a", "b", "c", "d", "e"]);
    marks(7, ["d"]);
    expect(ids()).toEqual(["d"]);
    expect(likedIndex(ids()).has("b")).toBe(false);
    expect(afterAppend.has("b")).toBe(true);
    expect(afterAppend.has("d")).toBe(false);
    marks(8, ["d", "f"], 7);
    expect(likedIndex(ids()).has("d")).toBe(true);
    expect(likedIndex(ids()).has("f")).toBe(true);
  });

  const liked = (rev: number, names: string[], prefix_len?: number) =>
    JSON.stringify({
      kind: "liked",
      rev,
      payload: {
        tracks: names.map((name) => ({ name })),
        prefix_len,
        loaded: true,
      },
    });

  it("appends once, handles a newer snapshot and accepts a full replacement", () => {
    const { connection, sockets } = harness("abc");
    const receive = sockets[0].handlers.message;
    receive(hello("t1"));
    receive(liked(1, ["A"]));
    const first = connection.getState().channels.liked!.payload.tracks;
    receive(liked(2, ["B"], 1));
    const payload = connection.getState().channels.liked!.payload;
    expect(payload.tracks[0]).toBe(first[0]);
    expect(first).toHaveLength(1);
    expect(payload.tracks.map((row) => row.name)).toEqual(["A", "B"]);
    expect(payload.prefix_len).toBeUndefined();
    receive(liked(3, ["A", "B", "C"]));
    receive(liked(2, ["B"], 1));
    receive(liked(3, ["C"], 2));
    receive(liked(4, ["C", "D"], 2));
    const names = () =>
      connection
        .getState()
        .channels.liked!.payload.tracks.map((row) => row.name);
    expect(names()).toEqual(["A", "B", "C", "D"]);
    receive(liked(5, ["replacement"]));
    expect(names()).toEqual(["replacement"]);
  });

  it("asks the socket for a full list instead of applying an orphaned tail", () => {
    const { connection, sockets } = harness("abc");
    const receive = sockets[0].handlers.message;
    receive(hello("t1"));
    receive(liked(3, ["C"], 2));
    expect(connection.getState().channels.liked).toBeUndefined();
    expect(sockets[0].sent).toEqual([
      JSON.stringify({ type: "refresh_liked" }),
    ]);
    receive(liked(3, ["A", "B", "C"]));
    expect(connection.getState().channels.liked!.payload.tracks).toHaveLength(
      3,
    );
  });
});

describe("the Home page messages", () => {
  it("shares the changelog request across mounts and retries after a disconnect", () => {
    const { connection, sockets, retries } = harness("abc");
    connection.askChangelog();
    sockets[0].handlers.message(hello("t1"));
    connection.askChangelog();
    connection.askChangelog();
    expect(sockets[0].sent).toHaveLength(1);
    sockets[0].handlers.close();
    retries[0]();
    sockets[1].handlers.message(hello("t1"));
    connection.askChangelog();
    expect(sockets[1].sent).toEqual([JSON.stringify({ type: "changelog" })]);
  });

  it("asks for the changelog and keeps the welcome lines and the answer", () => {
    const { connection, sockets } = harness("abc");
    sockets[0].handlers.message(hello("t1"));
    connection.askChangelog();
    expect(sockets[0].sent).toEqual([JSON.stringify({ type: "changelog" })]);

    const welcome = {
      streak: null,
      counter: "Loading global song count...",
      discord: "Join us",
      banner: "S",
      banner_gradient: true,
    };
    sockets[0].handlers.message(
      JSON.stringify({ kind: "welcome", payload: welcome }),
    );
    sockets[0].handlers.message(
      JSON.stringify({ kind: "changelog", payload: "## [v1]" }),
    );

    expect(connection.getState().welcome).toEqual(welcome);
    expect(connection.getState().changelog).toBe("## [v1]");
  });
});
