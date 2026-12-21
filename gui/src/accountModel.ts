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

/** Names the library the page shows: a number for each one of YouTube Music, null for Spotify's. */
export function libraryKey(source: SourcePayload | null): number | null {
  return source?.library_epoch ?? null;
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
