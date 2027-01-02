import { describe, expect, it } from "vitest";
import { SIGNED_IN, SIGNED_OUT, sourcePayload } from "../e2e/fixtures";
import {
  libraryKey,
  selectedChannel,
  sessionsOf,
  settingsAccount,
} from "./accountModel";
import type { Source } from "./bindings/Source";

const source = (
  active: Source,
  account = SIGNED_IN,
  spotify_connected = false,
) => sourcePayload(active, { spotify_connected, youtube_music: account });

const second = {
  ...SIGNED_IN,
  channels: SIGNED_IN.channels.map((channel) => ({
    ...channel,
    selected: !channel.selected,
  })),
};

describe("libraryKey", () => {
  it("is one library for Spotify and every source that has none", () => {
    const spotify = libraryKey(source("Spotify"));
    expect(libraryKey(source("Local"))).toBe(spotify);
    expect(libraryKey(source("Spotify", SIGNED_OUT))).toBe(spotify);
    expect(libraryKey(null)).toBe(spotify);
  });

  it("is another library for each one that the server numbers", () => {
    const numbered = (library_epoch: number) =>
      libraryKey({ ...source("YouTubeMusic"), library_epoch });
    const keys = [libraryKey(source("Spotify")), numbered(0), numbered(1)];
    expect(new Set(keys).size).toBe(3);
  });

  it("stays when the channel list of the same library arrives", () => {
    const at = { ...source("YouTubeMusic", second), library_epoch: 2 };
    const early = { ...SIGNED_IN, channels: [] };
    expect(libraryKey({ ...at, youtube_music: early })).toBe(libraryKey(at));
  });
});

describe("sessionsOf", () => {
  it("needs the Spotify session for the library of every other source", () => {
    for (const active of ["Spotify", "Local"] as const)
      for (const spotify of [true, false])
        expect(sessionsOf(source(active, SIGNED_IN, spotify))).toEqual({
          spotify,
          library: spotify,
        });
    expect(sessionsOf(null)).toEqual({ spotify: false, library: false });
  });

  it("keeps the two sessions apart while the YouTube Music library shows", () => {
    expect(sessionsOf(source("YouTubeMusic"))).toEqual({
      spotify: false,
      library: true,
    });
    expect(sessionsOf(source("YouTubeMusic", SIGNED_OUT, true))).toEqual({
      spotify: true,
      library: false,
    });
  });
});

describe("settingsAccount", () => {
  it("stays out of the way until YouTube Music is used", () => {
    expect(settingsAccount(null)).toBeNull();
    expect(settingsAccount(source("Spotify", SIGNED_OUT))).toBeNull();
    expect(settingsAccount(source("YouTubeMusic", SIGNED_OUT))).toBe(
      SIGNED_OUT,
    );
    expect(settingsAccount(source("Spotify"))).toBe(SIGNED_IN);
    const waiting = { ...SIGNED_OUT, signing_in: true };
    expect(settingsAccount(source("Spotify", waiting))).toBe(waiting);
  });
});

describe("selectedChannel", () => {
  it("is the channel in use, and nothing before the list arrives", () => {
    expect(selectedChannel(SIGNED_IN)?.name).toBe("Sam");
    expect(selectedChannel(second)?.name).toBe("Sam Beats");
    expect(selectedChannel({ ...SIGNED_IN, channels: [] })).toBeNull();
  });
});
