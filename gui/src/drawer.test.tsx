import { renderToStaticMarkup } from "react-dom/server";
import { describe, expect, it } from "vitest";
import type { NowPlaying } from "./bindings/NowPlaying";
import type { QueuePayload } from "./bindings/QueuePayload";
import type { TrackInfo } from "./bindings/TrackInfo";
import { QueueDrawer } from "./QueueDrawer";
import { EN } from "./i18n";

const track = (name: string, uri: string): TrackInfo => ({
  uri,
  name,
  artists: ["Adele"],
  album: "21",
  duration_ms: 243_000,
  id: null,
  album_id: null,
  artist_refs: [],
  is_playable: true,
  is_local: false,
  track_number: 0,
  explicit: false,
  image_url: null,
  release_date: null,
});

const queue: QueuePayload = {
  now: null,
  native: [track("Lovesong", "file:///21/10.flac")],
  spotify: {
    currently_playing: null,
    items: [
      {
        kind: "track",
        track: track("Freeze", "spotify:track:1"),
        episode: null,
      },
      {
        kind: "episode",
        track: null,
        episode: {
          id: "e",
          uri: "spotify:episode:e",
          name: "Episode 400",
          duration_ms: 3_600_000,
          show_name: "Lex Fridman Podcast",
          description: "",
          release_date: "2026-10-01",
          is_playable: true,
          resume_point: null,
          image_url: null,
        },
      },
    ],
  },
};

const item = (uri: string): NowPlaying => ({
  title: "Set Fire to the Rain",
  artists: ["Adele"],
  album: "21",
  image_url: null,
  duration_ms: 243_000,
  uri,
  is_playing: true,
  is_live: false,
  shuffle: false,
  repeat: "off",
  context_uri: null,
  context_name: null,
  quality: null,
});

const drawer = (uri: string, contents = queue) =>
  renderToStaticMarkup(
    <QueueDrawer
      queue={contents}
      item={item(uri)}
      send={() => {}}
      onClose={() => {}}
    />,
  );

describe("QueueDrawer", () => {
  it("lists now playing, the native queue and the read-only Spotify queue", () => {
    const html = drawer("spotify:track:0");
    expect(html).toMatch(/<section[^>]*aria-label="Queue"/);
    expect(html).toContain(">Now playing<");
    expect(html).toContain("Set Fire to the Rain");
    expect(html).toContain(">Next in queue<");
    expect(html).toMatch(
      /role="listbox"[^>]*aria-activedescendant="[^"]*queue-0"/,
    );
    expect(html).toMatch(/id="[^"]*queue-0"[^>]*aria-selected="true"/);
    expect(html).toContain("Lovesong");
    expect(html).toContain(">Next from: Spotify<");
    expect(html).toContain("Freeze");
  });

  it("offers a Clear button when songs are queued", () => {
    const html = drawer("spotify:track:0");
    expect(html).toMatch(/<button[^>]*>Clear<\/button>/);
  });

  it("hides the Clear button when nothing is queued", () => {
    const html = drawer("spotify:track:0", { ...queue, native: [] });
    expect(html).toContain("Nothing is queued.");
    expect(html).toContain("Freeze");
    expect(html).not.toMatch(/<button[^>]*>Clear<\/button>/);
  });

  it("lists a queued episode with its show name", () => {
    const html = drawer("spotify:track:0");
    expect(html).toMatch(
      /<strong>Episode 400<\/strong><span>Lex Fridman Podcast<\/span>/,
    );
    expect(html).toContain("1:00:00");
  });

  it("leaves unknown YouTube recording durations blank in the queue", () => {
    const recording = track("Recorded set", "youtube:recorded123");
    const html = drawer("youtube:recorded123", {
      ...queue,
      native: [
        { ...recording, duration_ms: 0 },
        {
          ...track("Live set", "youtube:livestream1"),
          duration_ms: 0,
          is_playable: false,
        },
        recording,
        { ...track("Station", "radio:station"), duration_ms: 0 },
      ],
    });
    expect(html.match(/<span class="time">[^<]*<\/span>/g)).toEqual([
      '<span class="time"></span>',
      `<span class="time">${EN.live}</span>`,
      '<span class="time">4:03</span>',
      `<span class="time">${EN.live}</span>`,
    ]);
  });

  it("hides the Spotify queue while another source plays", () => {
    const html = drawer("file:///21/05.flac");
    expect(html).not.toContain("Next from: Spotify");
    expect(html).not.toContain("Freeze");
  });

  it("offers a close button and no dialog", () => {
    const html = drawer("spotify:track:0");
    expect(html).toContain('aria-label="Close queue"');
    expect(html).not.toContain('role="dialog"');
  });
});
