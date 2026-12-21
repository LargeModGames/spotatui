import type { SourcePayload } from "./bindings/SourcePayload";
import type { YouTubeMusicAccount } from "./bindings/YouTubeMusicAccount";
import type { YouTubeMusicChannel } from "./bindings/YouTubeMusicChannel";

/** The channel in use; null before the list arrives. */
export function selectedChannel(
  account: YouTubeMusicAccount,
): YouTubeMusicChannel | null {
  return account.channels.find((channel) => channel.selected) ?? null;
}

/** The account that Settings shows: once YouTube Music is the source or has a sign-in. */
export function settingsAccount(
  source: SourcePayload | null,
): YouTubeMusicAccount | null {
  if (!source) return null;
  const account = source.youtube_music;
  return source.active === "YouTubeMusic" ||
    account.signed_in ||
    account.signing_in
    ? account
    : null;
}

/** Names the library the page shows. YouTube Music has one per channel; every other source shows Spotify's. */
export function libraryKey(source: SourcePayload | null): string {
  if (source?.active !== "YouTubeMusic") return "Spotify";
  const account = source.youtube_music;
  return JSON.stringify([
    "YouTubeMusic",
    account.signed_in,
    selectedChannel(account)?.id ?? null,
  ]);
}

/** The Spotify session, and the session of the shown library. The liked channel
 * lands after a source change, so it cannot answer for the library. */
export function sessionsOf(
  source: SourcePayload | null,
  spotify: boolean,
): { spotify: boolean; library: boolean } {
  return {
    spotify,
    library:
      source?.active === "YouTubeMusic"
        ? source.youtube_music.signed_in
        : spotify,
  };
}
