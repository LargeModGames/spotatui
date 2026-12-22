import { expect, test, type Page, type WebSocketRoute } from "@playwright/test";
import type { Action } from "../src/bindings/Action";
import type { ClientMessage } from "../src/bindings/ClientMessage";
import type { ServerMessage } from "../src/bindings/ServerMessage";
import { openWith, shot } from "./bridge";
import {
  discover,
  library,
  libraryUnavailable,
  playing,
  podcast,
  recentlyPlayed,
  settings,
  SIGNED_IN,
  SIGNED_OUT,
  stripedCover,
  youTubeMusic,
  youTubeMusicHome,
} from "./fixtures";

/** The playing item, as a song of YouTube Music. */
const nightcall = playing.map((message) =>
  message.kind === "playback" && message.payload.item
    ? {
        ...message,
        payload: {
          ...message.payload,
          item: {
            ...message.payload.item,
            title: "Nightcall",
            uri: "ytmusic:track:kavinsky",
          },
        },
      }
    : message,
);

/** Opens the page and counts the actions it sends; each `push` sends newer messages. */
async function openLive(page: Page, messages: ServerMessage[]) {
  const actions: string[] = [];
  let socket: WebSocketRoute;
  let rev = 1;
  /** Waits until the page has rendered what it received. */
  const settled = () => page.waitForTimeout(200);
  // A render between two messages, as with a slow socket, shows each in-between state.
  const push = async (next: ServerMessage[]) => {
    rev += 1;
    for (const message of next) {
      socket.send(
        JSON.stringify("rev" in message ? { ...message, rev } : message),
      );
      await page.evaluate(
        () => new Promise((done) => requestAnimationFrame(done)),
      );
    }
  };
  await page.routeWebSocket("**/ws", (ws) => {
    socket = ws;
    ws.onMessage((text) => {
      const message = JSON.parse(String(text)) as ClientMessage;
      if (message.type === "action")
        actions.push(JSON.stringify(message.action));
    });
    for (const message of messages) ws.send(JSON.stringify(message));
  });
  await page.goto("/#code=shot");
  const count = (action: Action) =>
    actions.filter((sent) => sent === JSON.stringify(action)).length;
  return { count, push, settled };
}

const libraryPanel = (page: Page) =>
  page.getByRole("navigation", { name: "Your Library" });

test("YouTube Music opens a saved show and plays the first available episode in context", async ({
  page,
}) => {
  const message = podcast.find((m) => m.kind === "show");
  const original = message?.payload.page;
  if (!message || !original) throw new Error("Missing podcast fixture");
  const context = "ytmusic:show:PLtalk";
  const show = { ...original.show, id: context, uri: context };
  const episodes = original.episodes.map((episode, index) => {
    const uri = "ytmusic:episode:episode000" + index;
    return { ...episode, uri, id: uri, is_playable: index > 0 };
  });
  const account = youTubeMusic(SIGNED_IN).map((m) =>
    m.kind === "library"
      ? {
          ...m,
          payload: {
            ...m.payload,
            saved_shows: [show],
            saved_show_ids: [context],
          },
        }
      : m,
  );
  const { count } = await openLive(page, [
    ...nightcall,
    ...account,
    { ...message, payload: { page: { ...original, show, episodes } } },
  ]);
  await libraryPanel(page).getByRole("button", { name: "Podcasts" }).click();
  await libraryPanel(page)
    .getByRole("button", { name: /Score Notes/ })
    .click();
  await expect(
    page.getByRole("button", { name: /Play The organ of Interstellar/ }),
  ).toBeDisabled();
  await page.getByRole("button", { name: "Play the newest episode" }).click();
  await expect
    .poll(() =>
      count({ PlayTrackInContext: { context, track: episodes[1].uri } }),
    )
    .toBe(1);
  await page.getByRole("button", { name: "Following", exact: true }).click();
  await expect.poll(() => count({ UnsaveShow: context })).toBe(1);
});

test("YouTube Music guests can host without a Spotify session", async ({
  page,
}) => {
  const { count } = await openLive(page, [
    ...nightcall,
    ...youTubeMusic(SIGNED_OUT),
    {
      kind: "party",
      rev: 1,
      payload: {
        phase: "disconnected",
        room: null,
        source: "YouTubeMusic",
        spotify_connected: false,
        available: true,
      },
    },
  ]);
  await page.getByText("Nightcall").first().waitFor();
  await page.keyboard.press("6");
  await expect(
    page.getByText("Everyone should choose YouTube Music before joining."),
  ).toBeVisible();
  await page.getByRole("button", { name: "Start a party" }).click();
  await expect.poll(() => count("StartParty")).toBe(1);
});

test("YouTube Music Up next follows the playing list across a browse switch", async ({
  page,
}) => {
  const frame = nightcall.find((m) => m.kind === "queue");
  const liked = youTubeMusic(SIGNED_IN).find((m) => m.kind === "liked");
  if (!frame || !liked) throw new Error("Missing queue fixture");
  const { push } = await openLive(page, [
    ...nightcall.filter((m) => m.kind !== "queue"),
    ...youTubeMusic(SIGNED_IN),
    {
      ...frame,
      payload: {
        ...frame.payload,
        now: null,
        native: frame.payload.native.slice(0, 1),
        youtube_music: liked.payload.tracks.slice(0, 1),
      },
    },
  ]);
  await page.getByText("Nightcall").first().waitFor();
  await page.keyboard.press("Shift+Q");
  const panel = page.getByRole("region", { name: "Queue" });
  await expect(panel.getByRole("option")).toHaveCount(1);
  await expect(panel.getByText("Midnight City")).toBeVisible();
  await push(library);
  await expect(panel.getByText("Midnight City")).toBeVisible();
});

test("only the YouTube Music playlist under a settled pointer is prefetched", async ({
  page,
}) => {
  const { count } = await openLive(page, [
    ...nightcall,
    ...youTubeMusic(SIGNED_IN),
  ]);
  const panel = libraryPanel(page);
  await panel.getByRole("button", { name: /Late night synths/ }).hover();
  await panel.getByRole("button", { name: /Live sessions/ }).hover();
  await expect
    .poll(() => count({ PrefetchPlaylist: "ytmusic:playlist:1" }))
    .toBe(1);
  expect(count({ PrefetchPlaylist: "ytmusic:playlist:3" })).toBe(0);
  await expect(page.getByText("Nightcall").first()).toBeVisible();
});

test("the YouTube Music sign-in", async ({ page }) => {
  await openWith(page, [...nightcall, ...youTubeMusic(SIGNED_OUT)]);
  await libraryPanel(page).getByRole("button", { name: "Sign in" }).waitFor();
  await shot(page, "youtube-music-sign-in");
});

test("a running YouTube Music sign-in", async ({ page }) => {
  await openWith(page, [
    ...nightcall,
    ...youTubeMusic({ ...SIGNED_OUT, signing_in: true }),
  ]);
  await libraryPanel(page).getByRole("button", { name: "Cancel" }).waitFor();
  await shot(page, "youtube-music-signing-in");
});

test("the YouTube Music home", async ({ page }) => {
  await openWith(page, [
    ...nightcall,
    ...youTubeMusic(SIGNED_IN),
    youTubeMusicHome,
  ]);
  await page.getByRole("button", { name: "Discover", exact: true }).click();
  await page.getByText("Hurry Up, We're Dreaming").waitFor();
  await shot(page, "youtube-music-home");
});

test("YouTube Music Liked Songs at 800 px", async ({ page }) => {
  await page.setViewportSize({ width: 800, height: 600 });
  await openWith(page, [...nightcall, ...youTubeMusic(SIGNED_IN)]);
  await libraryPanel(page).getByRole("button", { name: "Liked Songs" }).click();
  await page.getByText("Midnight City").waitFor();
  await shot(page, "youtube-music-liked-narrow");
});

test("the YouTube Music account in Settings", async ({ page }) => {
  await page.route("https://yt3.example/**", (route) =>
    route.fulfill({ contentType: "image/svg+xml", body: stripedCover }),
  );
  await openWith(page, [...nightcall, ...youTubeMusic(SIGNED_IN), ...settings]);
  await page.getByRole("button", { name: "Settings" }).click();
  const channel = page.getByRole("combobox", { name: "Channel" });
  await channel.scrollIntoViewIfNeeded();
  await shot(page, "youtube-music-account");
});

const LIKED: Action = { OpenLibrary: "LikedSongs" };
const HOME: Action = { OpenLibrary: "Discover" };
const RECENT: Action = { Navigate: "RecentlyPlayed" };

const noHome: ServerMessage = {
  kind: "discover",
  rev: 1,
  payload: { available: true, loading: false, shelves: null },
};

const nothingRecent: ServerMessage = {
  kind: "recently_played",
  rev: 1,
  payload: { tracks: [], last_context: null },
};

test("a source switch loads the open Liked Songs and the home page of the new account", async ({
  page,
}) => {
  const { count, push } = await openLive(page, [
    ...playing,
    ...library,
    ...discover,
  ]);

  await libraryPanel(page).getByRole("button", { name: "Liked Songs" }).click();
  await expect.poll(() => count(LIKED)).toBe(1);
  await push([...youTubeMusic(SIGNED_IN), noHome]);
  await expect.poll(() => count(LIKED)).toBe(2);
  expect(count(HOME)).toBe(0);

  await page.getByRole("button", { name: "Discover", exact: true }).click();
  await expect.poll(() => count(HOME)).toBeGreaterThan(0);
});

test("a switch to an account with no session sends no request for the open Liked Songs", async ({
  page,
}) => {
  const { count, push, settled } = await openLive(page, [
    ...playing,
    ...library,
  ]);
  const partyWithoutSpotify: ServerMessage = {
    kind: "party",
    rev: 1,
    payload: {
      phase: "disconnected",
      room: null,
      source: "YouTubeMusic",
      spotify_connected: false,
      available: true,
    },
  };

  await libraryPanel(page).getByRole("button", { name: "Liked Songs" }).click();
  await expect.poll(() => count(LIKED)).toBe(1);
  await push(youTubeMusic(SIGNED_OUT));
  await settled();
  expect(count(LIKED)).toBe(1);

  await push([partyWithoutSpotify, ...youTubeMusic(SIGNED_IN, 1)]);
  await expect.poll(() => count(LIKED)).toBe(2);
  await push(libraryUnavailable);
  await settled();
  expect(count(LIKED)).toBe(2);
});

test("back to Recently played loads the history of the channel that is in use now", async ({
  page,
}) => {
  const { count, push } = await openLive(page, [
    ...playing,
    ...youTubeMusic(SIGNED_IN),
    ...settings,
  ]);

  await libraryPanel(page)
    .getByRole("button", { name: "Recently played" })
    .click();
  await expect.poll(() => count(RECENT)).toBe(1);
  await push(recentlyPlayed);
  await page.getByText("Rolling in the Deep").first().waitFor();
  await page.getByRole("button", { name: "Settings" }).click();
  await push([...youTubeMusic(SIGNED_IN, 1), nothingRecent]);
  await page.getByRole("button", { name: "Go back" }).click();
  await expect.poll(() => count(RECENT)).toBe(2);
});

test("a sign-in on the open home page asks for the home of the account", async ({
  page,
}) => {
  const { count, push } = await openLive(page, [
    ...playing,
    ...youTubeMusic(SIGNED_OUT),
    noHome,
  ]);

  await page.getByRole("button", { name: "Discover", exact: true }).click();
  await expect.poll(() => count(HOME)).toBeGreaterThan(0);
  const asked = count(HOME);
  await push(youTubeMusic(SIGNED_IN, 1));
  await expect.poll(() => count(HOME)).toBe(asked + 1);
});
