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
    payload: { phase: "disconnected", room: null, available: false },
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
