import { describe, expect, it } from "vitest";
import {
  accountKind,
  canLike,
  clock,
  idOfUri,
  isAccountSource,
  isLikedContext,
  sourceOf,
  uriOfId,
  webLink,
} from "./format";

describe("sourceOf", () => {
  it("names the source of each scheme", () => {
    expect(sourceOf("spotify:track:4uLU6hMCjMI75M1A2tKUQC")).toBe("Spotify");
    expect(sourceOf("file:///music/21/05.flac")).toBe("Local");
    expect(sourceOf("qobuz:track:123")).toBe("Qobuz");
    expect(sourceOf("applemusic:0123456789ABCDEF")).toBe("AppleMusic");
    expect(sourceOf("subsonic:track:abc")).toBe("Subsonic");
    expect(sourceOf("youtube:dQw4w9WgXcQ")).toBe("YouTube");
    expect(sourceOf("ytmusic:track:dQw4w9WgXcQ")).toBe("YouTubeMusic");
    expect(sourceOf("radio:https://example.com/stream")).toBe("Radio");
  });

  it("has no source for a missing or unknown uri", () => {
    expect(sourceOf(null)).toBeNull();
    expect(sourceOf("")).toBeNull();
    expect(sourceOf("https://example.com/song.mp3")).toBeNull();
  });
});

describe("isAccountSource", () => {
  it("is true for the two providers with a library of their own", () => {
    expect(isAccountSource("Spotify")).toBe(true);
    expect(isAccountSource("YouTubeMusic")).toBe(true);
    expect(isAccountSource("YouTube")).toBe(false);
    expect(isAccountSource(null)).toBe(false);
  });
});

describe("accountKind", () => {
  it("reads the kind of an item that an account has", () => {
    expect(accountKind("spotify:album:a1")).toBe("album");
    expect(accountKind("ytmusic:episode:e1")).toBe("episode");
    expect(accountKind("qobuz:track:1")).toBeNull();
    expect(accountKind(undefined)).toBeNull();
  });
});

describe("canLike", () => {
  it("is for the songs of both accounts and the episodes of Spotify only", () => {
    expect(canLike("spotify:track:t1")).toBe(true);
    expect(canLike("spotify:episode:e1")).toBe(true);
    expect(canLike("ytmusic:track:t1")).toBe(true);
    expect(canLike("ytmusic:episode:e1")).toBe(false);
    expect(canLike("qobuz:track:1")).toBe(false);
    expect(canLike(null)).toBe(false);
  });
});

describe("isLikedContext", () => {
  it("knows the Liked Songs of each account", () => {
    expect(isLikedContext("spotify:user:alice:collection")).toBe(true);
    expect(isLikedContext("ytmusic:playlist:LM")).toBe(true);
    expect(isLikedContext("ytmusic:playlist:LMx")).toBe(false);
    expect(isLikedContext("spotify:playlist:1")).toBe(false);
    expect(isLikedContext(null)).toBe(false);
  });
});

describe("idOfUri", () => {
  it("is bare for Spotify and the URI for YouTube Music", () => {
    expect(idOfUri("spotify:artist:k1")).toBe("k1");
    expect(idOfUri("ytmusic:artist:UC1")).toBe("ytmusic:artist:UC1");
  });
});

describe("uriOfId", () => {
  it("completes a bare Spotify id and keeps a YouTube Music one", () => {
    expect(uriOfId("artist", "k1")).toBe("spotify:artist:k1");
    expect(uriOfId("artist", "ytmusic:artist:UC1")).toBe("ytmusic:artist:UC1");
  });
});

describe("webLink", () => {
  it("links a Spotify item to open.spotify.com", () => {
    expect(webLink("spotify:track:t1")).toBe(
      "https://open.spotify.com/track/t1",
    );
    expect(webLink("spotify:playlist:37i9dQZF1EP6YuccBxUcC1")).toBe(
      "https://open.spotify.com/playlist/37i9dQZF1EP6YuccBxUcC1",
    );
  });

  it("links a YouTube Music item to music.youtube.com", () => {
    expect(webLink("ytmusic:track:dQw4w9WgXcQ")).toBe(
      "https://music.youtube.com/watch?v=dQw4w9WgXcQ",
    );
    expect(webLink("ytmusic:playlist:PL_a-1")).toBe(
      "https://music.youtube.com/playlist?list=PL_a-1",
    );
    expect(webLink("ytmusic:album:MPREb_1")).toBe(
      "https://music.youtube.com/browse/MPREb_1",
    );
    expect(webLink("ytmusic:artist:UC1")).toBe(
      "https://music.youtube.com/channel/UC1",
    );
  });

  it("has no link for an item without a web page", () => {
    for (const uri of [
      "file:///music/rips",
      "youtube:abc",
      "spotify:playlist:",
    ])
      expect(webLink(uri)).toBeNull();
  });
});

describe("clock", () => {
  it("shows minutes and padded seconds", () => {
    expect(clock(0)).toBe("0:00");
    expect(clock(100_000)).toBe("1:40");
    expect(clock(242_973)).toBe("4:02");
  });

  it("adds hours from one hour", () => {
    expect(clock(3_600_000)).toBe("1:00:00");
    expect(clock(3_725_000)).toBe("1:02:05");
  });

  it("clamps a negative duration to zero", () => {
    expect(clock(-5)).toBe("0:00");
  });
});
