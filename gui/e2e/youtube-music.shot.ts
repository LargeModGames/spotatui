import { expect, test, type Page, type WebSocketRoute } from "@playwright/test";
import type { Action } from "../src/bindings/Action";
import type { ClientMessage } from "../src/bindings/ClientMessage";
import type { ServerMessage } from "../src/bindings/ServerMessage";
import { openWith, shot } from "./bridge";
import {
  discover,
  library,
  playing,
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

/** Opens the page and keeps the actions it sends; `push` sends more messages. */
async function openLive(page: Page, messages: ServerMessage[]) {
  const actions: Action[] = [];
  let socket: WebSocketRoute;
  const push = (next: ServerMessage[]) => {
    for (const message of next) socket.send(JSON.stringify(message));
  };
  await page.routeWebSocket("**/ws", (ws) => {
    socket = ws;
    ws.onMessage((text) => {
      const message = JSON.parse(String(text)) as ClientMessage;
      if (message.type === "action") actions.push(message.action);
    });
    push(messages);
  });
  await page.goto("/#code=shot");
  return { actions, push };
}

const later = (messages: ServerMessage[]) =>
  messages.map((message) =>
    "rev" in message ? { ...message, rev: 2 } : message,
  );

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

test("a source switch loads the open Liked Songs and the home page of the new account", async ({
  page,
}) => {
  const { actions, push } = await openLive(page, [
    ...playing,
    ...library,
    ...discover,
  ]);
  const liked: Action = { OpenLibrary: "LikedSongs" };
  const home: Action = { OpenLibrary: "Discover" };
  const count = (action: Action) =>
    actions.filter((sent) => JSON.stringify(sent) === JSON.stringify(action))
      .length;
  const empty: ServerMessage = {
    ...youTubeMusicHome,
    payload: { available: true, loading: false, shelves: null },
  } as ServerMessage;

  await libraryPanel(page).getByRole("button", { name: "Liked Songs" }).click();
  await expect.poll(() => count(liked)).toBe(1);
  push(later([...youTubeMusic(SIGNED_IN), empty]));
  await expect.poll(() => count(liked)).toBe(2);
  expect(count(home)).toBe(0);

  await page.getByRole("button", { name: "Discover", exact: true }).click();
  await expect.poll(() => count(home)).toBeGreaterThan(0);
});
