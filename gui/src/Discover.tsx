import { EN, type GuiStrings, sourceLabel } from "./i18n";
import { memo, useEffect, useRef } from "react";
import type { Action } from "./bindings/Action";
import type { DiscoverPayload } from "./bindings/DiscoverPayload";
import type { Source } from "./bindings/Source";
import "./Discover.css";
import type { OpenView } from "./nav";
import "./Pages.css";
import { asksDiscover, discoverView } from "./pagesModel";
import { Card, Shelf } from "./ui";

/** Discover: the shelves of Spotify's Made For You page, or of the YouTube Music home. */
export const Discover = memo(function Discover({
  s = EN,
  discover,
  source,
  connected,
  active,
  open,
  send,
}: {
  s?: GuiStrings;
  discover: DiscoverPayload | null;
  source: Source | null;
  connected: boolean;
  active: boolean;
  open: OpenView;
  send: (action: Action) => void;
}) {
  // The shell's open skips the fetch before a session is known; ask once it is.
  const asked = useRef<Source | null | undefined>(undefined);
  useEffect(() => {
    // A drop can swallow the ask, so a reconnect may ask once more. Shelves that
    // landed and then went away were those of another account.
    if (!connected || discover?.shelves) asked.current = undefined;
    if (
      !active ||
      asked.current === source ||
      !asksDiscover(discover, connected)
    )
      return;
    asked.current = source;
    send({ OpenLibrary: "Discover" });
  }, [active, connected, discover, source, send]);

  const youtubeMusic = source === "YouTubeMusic";
  const available = discover?.available ?? false;
  const shelves = discover?.shelves ?? [];
  const notice =
    shelves.length > 0 ? null : discover?.loading ? s.loading : s.nothing_here;
  return (
    <section className="discover" tabIndex={-1} data-focus>
      <div className="discover-head">
        <h1>{s.discover}</h1>
        <span>
          {youtubeMusic ? s.discover_intro_youtube_music : s.discover_intro}
        </span>
      </div>
      {!available ? (
        <p className="empty">{s.discover_needs_spotify}</p>
      ) : (
        <>
          <p className={notice ? "empty" : "sr-only"} role="status">
            {notice}
          </p>
          {shelves.map((shelf, index) => (
            <Shelf s={s} key={`${index}-${shelf.title}`} title={shelf.title}>
              {shelf.playlists.map((playlist) => (
                <Card
                  s={s}
                  key={playlist.uri}
                  image={playlist.image_url}
                  title={playlist.name}
                  subtitle={
                    playlist.description ??
                    (youtubeMusic
                      ? sourceLabel("YouTubeMusic", s)
                      : s.by_spotify)
                  }
                  onOpen={() => open(discoverView(playlist))}
                  onPlay={() =>
                    send({ PlayContext: { uri: playlist.uri, offset: null } })
                  }
                />
              ))}
            </Shelf>
          ))}
        </>
      )}
    </section>
  );
});
