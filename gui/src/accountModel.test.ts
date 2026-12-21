import { describe, expect, it } from "vitest";
import { SIGNED_IN, SIGNED_OUT } from "../e2e/fixtures";
import {
  libraryKey,
  selectedChannel,
  sessionsOf,
  settingsAccount,
} from "./accountModel";
import type { Source } from "./bindings/Source";
import type { SourcePayload } from "./bindings/SourcePayload";

const source = (active: Source, account = SIGNED_IN): SourcePayload => ({
  active,
  compiled: ["Spotify", "Local", "YouTubeMusic"],
  youtube_music: account,
});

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

  it("changes with the provider, the sign-in and the channel of YouTube Music", () => {
    const keys = [
      libraryKey(source("Spotify")),
      libraryKey(source("YouTubeMusic", SIGNED_OUT)),
      libraryKey(source("YouTubeMusic")),
      libraryKey(source("YouTubeMusic", second)),
    ];
    expect(new Set(keys).size).toBe(4);
  });
});

describe("sessionsOf", () => {
  it("reads the Spotify session from the liked channel while its library shows", () => {
    expect(sessionsOf(source("Spotify"), true, false)).toEqual({
      spotify: true,
      library: true,
    });
    expect(sessionsOf(null, false, true)).toEqual({
      spotify: false,
      library: false,
    });
  });

  it("keeps the two sessions apart while the YouTube Music library shows", () => {
    expect(sessionsOf(source("YouTubeMusic"), true, false)).toEqual({
      spotify: false,
      library: true,
    });
    expect(sessionsOf(source("YouTubeMusic", SIGNED_OUT), false, true)).toEqual(
      { spotify: true, library: false },
    );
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
