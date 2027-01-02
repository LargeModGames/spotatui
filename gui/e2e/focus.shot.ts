import { expect, test, type Page } from "@playwright/test";
import type { ServerMessage } from "../src/bindings/ServerMessage";
import type { TrackInfo } from "../src/bindings/TrackInfo";
import {
  hello,
  library,
  libraryFolders,
  partyHosting,
  playing,
  screenFrame,
  session,
  visualizerSetting,
} from "./fixtures";

/** Opens the page and keeps the socket, so a test can deliver messages later. */
async function openLive(
  page: Page,
  messages: ServerMessage[],
): Promise<(late: ServerMessage[]) => void> {
  let socket: { send: (data: string) => void } | null = null;
  await page.routeWebSocket("**/ws", (ws) => {
    socket = ws;
    for (const message of messages) ws.send(JSON.stringify(message));
  });
  await page.goto("/#code=shot");
  return (late: ServerMessage[]) => {
    for (const message of late) socket?.send(JSON.stringify(message));
  };
}

function lateTrack(name: string, id: string, artist: string): TrackInfo {
  return {
    uri: `spotify:track:${id}`,
    name,
    artists: [artist],
    album: "Late Album",
    duration_ms: 200_000,
    id,
    album_id: "late-album",
    artist_refs: [],
    is_playable: true,
    is_local: false,
    track_number: 1,
    explicit: false,
    image_url: null,
    release_date: null,
  };
}

/** The liked list with its tracks withheld: available, not yet loaded. */
const likedPending: ServerMessage = {
  kind: "liked",
  rev: 1,
  payload: {
    tracks: [],
    total: 0,
    has_more: false,
    available: true,
    loaded: false,
  },
};

/** The liked list arriving after navigation, with a later revision. */
const likedArrived: ServerMessage = {
  kind: "liked",
  rev: 2,
  payload: {
    tracks: [
      lateTrack("Late Arrival", "late-1", "Adele"),
      lateTrack("Second Late Arrival", "late-2", "Avicii"),
    ],
    total: 2,
    has_more: false,
    available: true,
    loaded: true,
  },
};

function queue(rev: number, native: TrackInfo[]): ServerMessage {
  return {
    kind: "queue",
    rev,
    payload: {
      now: null,
      spotify: { currently_playing: null, items: [] },
      native,
    },
  };
}

test("the queue keeps the selected item mounted across a long scroll and a removal", async ({
  page,
}) => {
  const native = Array.from({ length: 20_000 }, (_, i) =>
    lateTrack(`Queued ${i}`, String(i), "Artist"),
  );
  const send = await openLive(page, [...playing, ...library, queue(2, native)]);
  await page.locator(".playerbar .progress").waitFor();
  await page.keyboard.press("Shift+Q");
  const list = page.locator(".queue-panel").getByRole("listbox");
  const current = list.locator('[aria-selected="true"]');
  await expect(current).toContainText("Queued 0");
  await expect(current).toHaveAttribute("aria-setsize", "20000");
  await page.locator(".queue-panel .panel-body").evaluate((body) => {
    body.scrollTop = body.scrollHeight;
  });
  const last = list.locator('[aria-posinset="20000"]');
  await expect(last).toBeInViewport();
  await expect(current).toContainText("Queued 0");
  expect(await list.getByRole("option").count()).toBeLessThan(80);
  await last.click();
  await list.press("ArrowUp");
  await expect(current).toContainText("Queued 19998");
  await expect(current).toBeInViewport();
  await list.press("x");
  send([queue(3, [native[0], native[19999]])]);
  await expect(current).toContainText("Queued 19999");
  await expect(current).toBeInViewport();
  await expect(list.getByRole("option")).toHaveCount(2);
});

test("a queued song stays in view while J moves it", async ({ page }) => {
  let native = Array.from({ length: 40 }, (_, i) =>
    lateTrack(`Queued ${i}`, String(i), "Artist"),
  );
  const send = await openLive(page, [...playing, ...library, queue(2, native)]);
  await page.locator(".playerbar .progress").waitFor();
  await page.keyboard.press("Shift+Q");
  const list = page.locator(".queue-panel").getByRole("listbox");
  await expect(list).toBeFocused();
  const moved = list.locator('[aria-selected="true"]');
  for (let to = 1; to <= 20; to++) {
    await page.keyboard.press("J");
    native = [...native];
    native.splice(to, 0, ...native.splice(to - 1, 1));
    send([queue(2 + to, native)]);
    await expect(list.getByRole("option").nth(to)).toContainText("Queued 0");
  }
  await expect(moved).toContainText("Queued 0");
  await expect(moved).toBeInViewport({ ratio: 0.9 });
});

for (const [view, key] of [
  ["session", "4"],
  ["party", "6"],
]) {
  test(`the ${view} queue keeps its cursor across scrolls and live edits`, async ({
    page,
  }) => {
    const native = Array.from({ length: 1_000 }, (_, i) =>
      lateTrack(`Queued ${i}`, String(i), "Artist"),
    );
    const send = await openLive(page, [
      ...playing,
      ...library,
      ...partyHosting,
      queue(2, native),
    ]);
    await page.locator(".playerbar .progress").waitFor();
    await page.keyboard.press(key);
    const screen = page.locator(`.${view}`);
    const list = screen.locator(`ol[aria-activedescendant^="${view}-q-"]`);
    const current = list.locator('[aria-selected="true"]');
    await expect(current).toContainText("Queued 0");
    await screen.evaluate((node) => (node.scrollTop = node.scrollHeight));
    const last = list.locator('[aria-posinset="1000"]');
    await expect(last).toBeInViewport();
    await expect(current).toContainText("Queued 0");
    expect(await list.getByRole("option").count()).toBeLessThan(80);
    await last.click();
    for (let i = 0; i < 30; i++) await page.keyboard.press("ArrowUp");
    await expect(current).toContainText("Queued 969");
    await expect(current).toBeInViewport();
    // The page stays where the user scrolled it when another client moves the row away and back.
    await screen.evaluate((node) => (node.scrollTop = 1500));
    const away = [...native];
    away.splice(970, 0, ...away.splice(969, 1));
    send([queue(3, away)]);
    await expect(current).toHaveAttribute("aria-posinset", "971");
    send([queue(4, native)]);
    await expect(current).toHaveAttribute("aria-posinset", "970");
    expect(await screen.evaluate((node) => node.scrollTop)).toBe(1500);
    // A song change shifts the row index too.
    send([queue(5, native.slice(1))]);
    await expect(list.locator('[aria-setsize="999"]').first()).toBeAttached();
    expect(await screen.evaluate((node) => node.scrollTop)).toBe(1500);
    for (let i = 0; i < 29; i++) await page.keyboard.press("ArrowDown");
    await expect(current).toContainText("Queued 998");
    send([queue(6, [native[998], native[999]])]);
    await expect(list.getByRole("option")).toHaveCount(2);
    await expect(current).toContainText("Queued 998");
    await expect(current).toBeInViewport();
  });
}

test("the session queue stays on the screen when Earlier grows above it", async ({
  page,
}) => {
  await page.setViewportSize({ width: 1000, height: 640 });
  const native = Array.from({ length: 200 }, (_, i) =>
    lateTrack(`Queued ${i}`, String(i), "Artist"),
  );
  const send = await openLive(page, [
    ...playing,
    ...library,
    ...session,
    queue(2, native),
  ]);
  await page.locator(".playerbar .progress").waitFor();
  await page.keyboard.press("4");
  const screen = page.locator(".session");
  // WebKit has no scroll anchoring, so there the rows move and the offset stays.
  await screen.evaluate((node) => {
    node.style.setProperty("overflow-anchor", "none");
    node.scrollTop = 6_000;
  });
  const middleRow = () =>
    screen.evaluate((node) => {
      const box = node.getBoundingClientRect();
      return document
        .elementFromPoint(box.x + box.width / 2, box.y + box.height / 2)
        ?.closest('[id^="session-q-"]')?.id;
    });
  await expect.poll(middleRow).toBeTruthy();
  const before = await middleRow();
  const [earlier] = session;
  if (earlier.kind !== "session") throw new Error("session fixture");
  const play = earlier.payload[0];
  send([
    {
      ...earlier,
      rev: 2,
      payload: Array.from({ length: 40 }, (_, i) => ({
        ...play,
        started_at_ms: play.started_at_ms + i,
      })),
    },
  ]);
  await expect.poll(middleRow).not.toBe(before);
  await expect.poll(middleRow).toBeTruthy();
});

test("large lists mount a bounded set of rows and keep the keyboard cursor", async ({
  page,
}) => {
  const tracks = Array.from({ length: 20_000 }, (_, i) =>
    lateTrack(`Song ${i}`, String(i), "Artist"),
  );
  const send = await openLive(page, [
    hello,
    ...playing,
    ...library,
    { kind: "liked_marks", rev: 2, payload: ["0"] },
    {
      kind: "liked",
      rev: 2,
      payload: {
        tracks: tracks.slice(0, -50),
        total: tracks.length,
        has_more: true,
        available: true,
        loaded: true,
      },
    },
  ]);
  await page.locator("button.library-row", { hasText: "Liked Songs" }).click();
  const list = page.getByRole("listbox");
  await expect(list.locator("#liked-0")).toBeInViewport();
  await expect(list.locator("#liked-0")).toHaveAttribute(
    "aria-setsize",
    "19950",
  );
  await expect(list.locator("#liked-0 .row-heart")).toHaveClass(/liked/);
  send([
    { kind: "liked_marks", rev: 3, since: 2, payload: ["19999"] },
    {
      kind: "liked",
      rev: 3,
      payload: {
        tracks: tracks.slice(-50),
        prefix_len: 19_950,
        total: tracks.length,
        has_more: false,
        available: true,
        loaded: true,
      },
    },
  ]);
  await expect(list.locator("#liked-0")).toHaveAttribute(
    "aria-setsize",
    "20000",
  );
  expect(await list.getByRole("option").count()).toBeLessThan(80);
  await list.press("End");
  const last = list.locator("#liked-19999");
  await expect(last).toBeInViewport();
  await expect(last).toHaveAttribute("aria-posinset", "20000");
  await expect(last).toHaveAttribute("aria-setsize", "20000");
  await expect(last.locator(".row-heart")).toHaveClass(/liked/);
  await list.press("Shift+F10");
  await expect(page.getByRole("menu")).toBeVisible();
  await page.keyboard.press("Escape");
  await expect(list).toBeFocused();
  const screen = page.locator('.screen[data-area="liked"]');
  await screen.evaluate((node) => {
    node.scrollTop = node.scrollHeight / 2;
  });
  await expect(list.locator("#liked-10000")).toBeInViewport();
  await expect(last).toHaveAttribute("aria-selected", "true");
  await expect(list).toHaveAttribute("aria-activedescendant", "liked-19999");
  await list.locator("#liked-10000").click();
  await list.press("j");
  await expect(list).toHaveAttribute("aria-activedescendant", "liked-10001");
  // The heart keeps the focus until its row leaves the window; the list takes it then.
  await list.locator("#liked-10003").hover();
  await list.locator("#liked-10003 .row-heart").click();
  await expect(list.locator("#liked-10003 .row-heart")).toBeFocused();
  await screen.evaluate((node) => (node.scrollTop = 0));
  await expect(list).toBeFocused();
  await page.keyboard.press("k");
  await expect(list).toHaveAttribute("aria-activedescendant", "liked-10000");
  await page.setViewportSize({ width: 900, height: 640 });
  await list.press("Home");
  await expect(list.locator("#liked-0")).toBeInViewport();
  await screen.locator(".list-filter").fill("Song 19999");
  await expect(list.getByRole("option")).toHaveCount(1);
  await expect(list.locator("#liked-0")).toContainText("Song 19999");
  await expect(list.locator("#liked-0 .row-heart")).toHaveClass(/liked/);
  send([{ kind: "liked_marks", rev: 4, payload: ["0"] }]);
  await expect(list.locator("#liked-0 .row-heart")).not.toHaveClass(/liked/);
});

test("a sidebar activation keeps focus on the control until the list lands, then hands the keyboard to it", async ({
  page,
}) => {
  const send = await openLive(page, [
    hello,
    ...playing,
    ...library,
    likedPending,
  ]);
  const liked = page.locator("button.library-row", { hasText: "Liked Songs" });
  await liked.waitFor();

  // Keyboard activation retains the opener in every engine, including WebKit.
  await liked.focus();
  await liked.press("Enter");
  await expect(liked).toBeFocused();
  await expect(page.getByRole("listbox")).toHaveCount(0);

  send([likedArrived]);
  await page.getByRole("listbox").waitFor();
  await expect(page.getByRole("listbox")).toBeFocused();

  await page.keyboard.press("j");
  await expect(page.getByRole("listbox")).toHaveAttribute(
    "aria-activedescendant",
    "liked-1",
  );
  await page.keyboard.press("k");
  await expect(page.getByRole("listbox")).toHaveAttribute(
    "aria-activedescendant",
    "liked-0",
  );
});

test("a list that lands after focus moved elsewhere never steals the keyboard", async ({
  page,
}) => {
  const send = await openLive(page, [
    hello,
    ...playing,
    ...library,
    likedPending,
  ]);
  const liked = page.locator("button.library-row", { hasText: "Liked Songs" });
  await liked.waitFor();

  await liked.focus();
  await liked.press("Enter");

  // The user tabs to the next control while the list is still loading.
  await page.keyboard.press("Tab");
  await expect(liked).not.toBeFocused();

  send([likedArrived]);
  await page.getByRole("listbox").waitFor();
  await expect(page.getByRole("listbox")).not.toBeFocused();
});

test("offscreen playlists retain tab order and open the correct ownership menu", async ({
  page,
}) => {
  const source = library.find((message) => message.kind === "library");
  if (!source || source.kind !== "library") throw new Error("library fixture");
  const spotify = Array.from({ length: 500 }, (_, i) => ({
    ...source.payload.spotify[0],
    uri: `spotify:playlist:${i}`,
    name: `Playlist ${i}`,
  }));
  const send = await openLive(page, [...playing, ...library]);
  send([
    {
      ...source,
      rev: 2,
      payload: { ...source.payload, spotify, editable: [spotify[499].uri] },
    },
  ]);
  const rows = page.locator(".library-rows [data-playlist-uri]");
  await expect(rows).toHaveCount(500);
  await rows.nth(498).focus();
  await page.keyboard.press("Tab");
  const last = rows.last();
  await expect(last).toBeFocused();
  await expect(last).toBeInViewport();
  await last.press("Shift+F10");
  await expect(page.getByRole("menu")).toContainText("Delete");
  await page.keyboard.press("Escape");
  await expect(last).toBeFocused();
  await page.keyboard.press("Shift+Tab");
  await expect(rows.nth(498)).toBeFocused();
  await page.keyboard.press("Shift+F10");
  await expect(page.getByRole("menu")).toContainText(
    "Remove from Your Library",
  );
});

test("sidebar playlist sorting keeps keyboard focus on the same playlist", async ({
  page,
}) => {
  const source = libraryFolders.find((message) => message.kind === "library");
  if (!source || source.kind !== "library" || !source.payload.folders)
    throw new Error("folder fixture");
  const send = await openLive(page, [...playing, ...libraryFolders]);
  const playlist = page.locator("button.library-row", {
    hasText: "Kygo & friends",
  });
  await playlist.focus();
  await expect(playlist).toBeFocused();
  const [folder, first, second, third] = source.payload.folders;
  send([
    {
      ...source,
      rev: 2,
      payload: {
        ...source.payload,
        playlist_sidebar_order: "recently_played",
        folders: [folder, third, second, first],
      },
    },
  ]);
  await expect(
    page.getByRole("combobox", { name: "Sort playlists" }),
  ).toHaveValue("recently_played");
  await expect(playlist).toBeFocused();
});

test("the seek bar, clock and lyrics advance together between ticks and follow seeks", async ({
  page,
}) => {
  const song = playing.find((m) => m.kind === "playback");
  if (!song?.payload.item) throw new Error("playback fixture");
  const item = { ...song.payload.item, duration_ms: 100_000 };
  const play = (rev: number, is_playing: boolean): ServerMessage => ({
    ...song,
    rev,
    payload: { ...song.payload, item: { ...item, is_playing } },
  });
  const tick = (payload: number): ServerMessage => ({ kind: "tick", payload });
  const send = await openLive(page, [
    ...playing,
    play(2, false),
    tick(10_000),
    {
      kind: "lyrics",
      rev: 1,
      payload: {
        status: "found",
        synced: true,
        lines: [
          { at_ms: 0, text: "First" },
          { at_ms: 11_250, text: "Middle" },
          { at_ms: 26_000, text: "Last" },
        ],
      },
    },
  ]);
  const slider = page.getByRole("slider", { name: "Seek", exact: true });
  const current = page.locator('.lyrics-page [aria-current="true"]');
  const percent = () =>
    slider.evaluate((node) => {
      const box = node.getBoundingClientRect();
      const filled = node
        .querySelector(".meter-track > div")!
        .getBoundingClientRect();
      return Math.round((100 * (filled.right - box.left)) / box.width);
    });
  await expect(slider).toHaveAttribute("aria-valuenow", "10");
  await page.keyboard.press("l");
  await expect(current).toHaveText("First");
  send([play(3, true)]);
  await expect(current).toHaveText("Middle");
  await expect.poll(percent).toBeGreaterThan(10);
  await expect(slider).not.toHaveAttribute("aria-valuenow", "10");

  send([play(4, false), tick(30_000)]);
  await expect(current).toHaveText("Last");
  await expect(slider).toHaveAttribute("aria-valuenow", "30");
  await expect.poll(percent).toBe(30);
  await expect(page.locator(".playerbar .progress")).toContainText("0:30");

  send([play(5, true), tick(1_000)]);
  await expect(current).toHaveText("First");
  await expect.poll(percent).toBeLessThan(10);
  const box = (await slider.boundingBox())!;
  await page.mouse.move(box.x + box.width / 2, box.y + box.height / 2);
  await page.mouse.down();
  await page.mouse.move(box.x + box.width * 0.75, box.y + box.height / 2);
  send([tick(30_000)]);
  await expect(current).toHaveText("Last");
  await expect.poll(percent).toBeCloseTo(75, -1);
  await page.mouse.up();
  await expect.poll(percent).toBeLessThan(40);
});

test("the banner animates only while in view and outside the Room", async ({
  page,
}) => {
  await page.emulateMedia({ reducedMotion: "no-preference" });
  await openLive(page, [
    ...playing,
    { kind: "changelog", payload: "## Release\n" + "- A change\n".repeat(90) },
    {
      kind: "welcome",
      payload: {
        banner: "Logo",
        banner_gradient: true,
        counter: "",
        discord: "",
        streak: null,
      },
    },
  ]);
  const banner = page.locator(".welcome-banner");
  await expect(banner).toHaveCSS("animation-play-state", "running");
  const screen = page.locator(".screen").filter({ has: banner });
  await screen.evaluate((node) => node.scrollTo(0, node.scrollHeight));
  await expect(banner).toHaveCSS("animation-play-state", "paused");
  await screen.evaluate((node) => node.scrollTo(0, 0));
  await expect(banner).toHaveCSS("animation-play-state", "running");
  await page.keyboard.press("r");
  await expect(page.locator(".room-layer")).toBeVisible();
  await expect(banner).toHaveCSS("animation-play-state", "paused");
  await page.keyboard.press("r");
  await expect(page.locator(".room-layer")).toHaveCount(0);
  await expect(banner).toHaveCSS("animation-play-state", "running");
});

test("a paused visualizer settles and wakes for sound, size and playback changes", async ({
  page,
}) => {
  await page.addInitScript(() => {
    const proto = CanvasRenderingContext2D.prototype;
    const clear = proto.clearRect;
    proto.clearRect = function (...args) {
      if (this.canvas.classList.contains("viz-screen-canvas")) {
        const data = this.canvas.dataset;
        data.draws = String(Number(data.draws ?? 0) + 1);
      }
      clear.apply(this, args);
    };
  });

  const song = playing.find((m) => m.kind === "playback");
  if (!song?.payload.item) throw new Error("playback fixture");
  const item = song.payload.item;
  const play = (rev: number, is_playing: boolean): ServerMessage => ({
    ...song,
    rev,
    payload: { ...song.payload, item: { ...item, is_playing } },
  });
  const send = await openLive(page, [
    ...playing,
    ...library,
    visualizerSetting("Spectrum"),
    play(2, false),
  ]);
  await page.getByRole("button", { name: "Visualizer", exact: true }).click();
  const canvas = page.locator(".viz-screen-canvas:visible");
  const draws = async () => Number(await canvas.getAttribute("data-draws"));
  const atRest = () =>
    canvas.evaluate(async (node) => {
      const first = node.getAttribute("data-draws");
      for (let i = 0; i < 6; i++) await new Promise(requestAnimationFrame);
      return first === node.getAttribute("data-draws");
    });
  await expect.poll(draws).toBeGreaterThan(0);
  send([{ kind: "visualizer_screen", payload: { bands: [], wave: [] } }]);
  await expect.poll(atRest).toBe(true);
  const quiet = await draws();
  send([screenFrame(24)]);
  await expect.poll(draws).toBeGreaterThan(quiet + 3);
  // Even without another packet, stale sound falls and then rests.
  await expect.poll(atRest).toBe(true);
  const height = await canvas.getAttribute("height");
  await page.setViewportSize({ width: 1200, height: 677 });
  await expect(canvas).not.toHaveAttribute("height", height!);

  await page.locator(".viz-screen:visible select").selectOption("Cassette");
  await expect.poll(atRest).toBe(true);
  const paused = await draws();
  send([play(3, true)]);
  await expect.poll(draws).toBeGreaterThan(paused + 3);
  send([play(4, false)]);
  await expect.poll(atRest).toBe(true);
});
