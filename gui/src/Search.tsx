import { EN, type GuiStrings, fmt, tabLabel, sourceLabel } from "./i18n";
import {
  memo,
  useCallback,
  useLayoutEffect,
  useRef,
  useState,
  type KeyboardEvent,
} from "react";
import type { Action } from "./bindings/Action";
import type { AlbumInfo } from "./bindings/AlbumInfo";
import type { ArtistInfo } from "./bindings/ArtistInfo";
import type { PlaylistInfo } from "./bindings/PlaylistInfo";
import type { SearchPayload } from "./bindings/SearchPayload";
import type { ShowInfo } from "./bindings/ShowInfo";
import type { SourcePayload } from "./bindings/SourcePayload";
import type { TrackInfo } from "./bindings/TrackInfo";
import { clock, sourceOf } from "./format";
import { Glyph } from "./Icon";
import { KeyHints } from "./KeyHints";
import { clampCursor, playRequest, step } from "./libraryModel";
import type { OpenView } from "./nav";
import "./Search.css";
import {
  otherSources,
  scopeLabel,
  showView,
  TABS,
  tabHasResults,
  year,
  type Tab,
} from "./searchModel";
import { SourceBadge } from "./SourceBadge";
import { Card, Cover, PlayButton, Shelf, stop } from "./ui";

/** The songs the All view lists next to the top result. */
const TOP_SONGS = 4;
/** The cards of each shelf in the All view. */
const SHELF_CARDS = 6;

type Send = (action: Action) => void;

/** The Search results: the filter chips, the top result and songs, then shelves per kind. */
export const Search = memo(function Search({
  s = EN,
  search,
  waiting,
  source,
  playingUri,
  query,
  run,
  open,
  send,
}: {
  s?: GuiStrings;
  search: SearchPayload | null;
  /** A search the shell ran has no answer yet. */
  waiting: boolean;
  source: SourcePayload | null;
  playingUri: string | null;
  query: string;
  /** Runs a search through the shell, which shows the wait. */
  run: (query: string) => void;
  open: OpenView;
  send: Send;
}) {
  const [chosenTab, setTab] = useState<Tab>("All");
  // A tab the new results leave empty falls back to All instead of hiding them.
  const tab: Tab =
    search && tabHasResults(search, chosenTab) ? chosenTab : "All";
  // The cursor belongs to one result set; new results start it at the top.
  const [wantFor, setWantFor] = useState<{ query: string | null; row: number }>(
    { query: null, row: 0 },
  );
  const resultQuery = search?.query ?? null;
  // Store the reset, so results for an earlier query start at the top when they come back.
  if (wantFor.query !== resultQuery) setWantFor({ query: resultQuery, row: 0 });
  const want = wantFor.query === resultQuery ? wantFor.row : 0;
  const setWant = (row: number) => setWantFor({ query: resultQuery, row });

  const active = source?.active ?? null;
  const compiled = source?.compiled ?? [];
  const tracks = search?.tracks ?? [];
  const artists = search?.artists ?? [];
  const albums = search?.albums ?? [];
  const playlists = search?.playlists ?? [];
  const shows = (search?.shows ?? []).filter((show) => show.id !== null);
  const asked = query.trim();
  const others = active && asked ? otherSources(compiled, active) : [];
  const rerun = () => {
    if (asked) run(asked);
  };
  const nothing =
    tracks.length +
      artists.length +
      albums.length +
      playlists.length +
      shows.length ===
    0;
  const status = waiting
    ? s.searching
    : search?.ran && nothing
      ? fmt(s.no_search_results, { query: search.query ?? asked })
      : null;
  const top: Top | null = artists[0]
    ? { kind: "artist", artist: artists[0] }
    : albums[0]
      ? { kind: "album", album: albums[0] }
      : null;
  const shown = tab === "Songs" ? tracks : tracks.slice(0, TOP_SONGS);
  const songs = (full: boolean) =>
    search && (
      <ResultTracks
        s={s}
        tracks={shown}
        full={full}
        liked={search.liked}
        cursor={clampCursor(want, shown.length)}
        playingUri={playingUri}
        onCursor={setWant}
        send={send}
      />
    );
  const cap = <T,>(list: T[]) =>
    tab === "All" ? list.slice(0, SHELF_CARDS) : list;
  // The sticky track header sits under the bar, which grows when its chips wrap.
  const page = useRef<HTMLDivElement>(null);
  const bar = useRef<HTMLDivElement>(null);
  useLayoutEffect(() => {
    const root = page.current;
    const sticky = bar.current;
    if (!root || !sticky) return;
    const observer = new ResizeObserver(() =>
      root.style.setProperty("--search-bar-height", `${sticky.offsetHeight}px`),
    );
    observer.observe(sticky);
    return () => observer.disconnect();
  }, []);

  return (
    <div ref={page} className="search-page">
      <div ref={bar} className="search-bar">
        {search?.ran && (
          <div className="search-chips" role="group" aria-label={s.result_type}>
            {TABS.map((name) => (
              <button
                key={name}
                type="button"
                aria-pressed={tab === name}
                disabled={!tabHasResults(search, name)}
                onClick={() => setTab(name)}
              >
                {tabLabel(name, s)}
              </button>
            ))}
          </div>
        )}
        {active && compiled.length > 1 && (
          <select
            className="search-scope"
            aria-label={s.search_in}
            value={active}
            onChange={(event) => {
              const picked = compiled.find((s) => s === event.target.value);
              if (!picked) return;
              send({ SelectSource: picked });
              rerun();
            }}
          >
            {compiled.map((choice) => (
              <option key={choice} value={choice}>
                {scopeLabel(choice, s)}
              </option>
            ))}
          </select>
        )}
      </div>
      {/* Live region stays mounted; replacing it with populated text can be missed. */}
      <p className={status ? "search-note" : "sr-only"} role="status">
        {status}
      </p>
      {!search?.ran ? (
        !waiting && (
          <div className="search-empty">
            <Glyph name="search" size={48} />
            <h1>{s.search_intro}</h1>
            <p>{s.search_instructions}</p>
            {active && compiled.length <= 1 && <p>{scopeLabel(active, s)}</p>}
          </div>
        )
      ) : nothing ? null : (
        <>
          {tab === "All" && (top || tracks.length > 0) && (
            <div className={top ? "search-lead wide" : "search-lead"}>
              {top && (
                <section aria-label={s.top_result}>
                  <h2>{s.top_result}</h2>
                  <TopResult s={s} top={top} open={open} send={send} />
                </section>
              )}
              {tracks.length > 0 && (
                <section aria-label={s.songs}>
                  <h2>{s.songs}</h2>
                  {songs(false)}
                </section>
              )}
            </div>
          )}
          {tab === "Songs" && (
            <section className="search-songs" aria-label={s.songs}>
              {songs(true)}
            </section>
          )}
          {(tab === "All" || tab === "Artists") && artists.length > 0 && (
            <Shelf s={s} title={s.artists}>
              {cap(artists).map((artist, index) => (
                <ArtistCard
                  s={s}
                  key={`${index}-${artist.uri ?? artist.name}`}
                  artist={artist}
                  open={open}
                  send={send}
                />
              ))}
            </Shelf>
          )}
          {(tab === "All" || tab === "Albums") && albums.length > 0 && (
            <Shelf s={s} title={s.albums}>
              {cap(albums).map((album, index) => (
                <AlbumCard
                  s={s}
                  key={`${index}-${album.uri ?? album.name}`}
                  album={album}
                  open={open}
                  send={send}
                />
              ))}
            </Shelf>
          )}
          {(tab === "All" || tab === "Playlists") && playlists.length > 0 && (
            <Shelf s={s} title={s.playlists}>
              {cap(playlists).map((playlist, index) => (
                <PlaylistCard
                  s={s}
                  key={`${index}-${playlist.uri}`}
                  playlist={playlist}
                  open={open}
                  send={send}
                />
              ))}
            </Shelf>
          )}
          {(tab === "All" || tab === "Podcasts") && shows.length > 0 && (
            <Shelf s={s} title={s.podcasts}>
              {cap(shows).map((show, index) => (
                <ShowCard
                  s={s}
                  key={`${index}-${show.id}`}
                  show={show}
                  open={open}
                />
              ))}
            </Shelf>
          )}
        </>
      )}
      {search?.ran && others.length > 0 && (
        <section className="search-others" aria-label={s.search_other_source}>
          <h2>{s.search_other_source}</h2>
          {others.map((other) => (
            <button
              key={other}
              type="button"
              onClick={() => {
                send({ SelectSource: other });
                rerun();
              }}
            >
              <SourceBadge s={s} source={other} />
              <span>
                {fmt(s.search_other_query, {
                  query: asked,
                  source: sourceLabel(other, s),
                })}
              </span>
            </button>
          ))}
        </section>
      )}
      <KeyHints
        hints={[s.hint_move, s.hint_play, s.hint_queue, s.hint_search]}
      />
    </div>
  );
});

type Top =
  { kind: "artist"; artist: ArtistInfo } | { kind: "album"; album: AlbumInfo };

function play(uri: string | null, send: Send) {
  if (uri) send({ PlayContext: { uri, offset: null } });
}

/** The page id of a Spotify hit; other sources have no artist or album page, so their hits play. */
function spotifyId(id: string | null, uri: string | null): string | null {
  return id !== null && sourceOf(uri) === "Spotify" ? id : null;
}

function openArtist(artist: ArtistInfo, open: OpenView, send: Send) {
  const id = spotifyId(artist.id, artist.uri);
  if (id) open({ page: "artist", id, name: artist.name });
  else play(artist.uri, send);
}

function openAlbum(album: AlbumInfo, open: OpenView, send: Send) {
  const id = spotifyId(album.id, album.uri);
  if (id) open({ page: "album", id });
  else play(album.uri, send);
}

function albumLine(album: AlbumInfo): string {
  return [
    year(album.release_date),
    album.artists.map((artist) => artist.name).join(", "),
  ]
    .filter(Boolean)
    .join(" · ");
}

function TopResult({
  s = EN,
  top,
  open,
  send,
}: {
  s?: GuiStrings;
  top: Top;
  open: OpenView;
  send: Send;
}) {
  const artist = top.kind === "artist";
  const name = artist ? top.artist.name : top.album.name;
  const uri = artist ? top.artist.uri : top.album.uri;
  return (
    <div className="search-top">
      <button
        type="button"
        className="search-top-open"
        onClick={() =>
          artist
            ? openArtist(top.artist, open, send)
            : openAlbum(top.album, open, send)
        }
      >
        <Cover
          src={artist ? top.artist.image_url : top.album.image_url}
          size={92}
          round={artist}
          fallback={artist ? "user" : "music"}
        />
        <span className="search-top-name">{name}</span>
        <span className="search-top-kind">
          <span className="search-kind">{artist ? s.artist : s.album}</span>
          {!artist && albumLine(top.album)}
        </span>
      </button>
      {uri && (
        <span className="search-top-play">
          <PlayButton
            label={fmt(s.play_named, { name: name })}
            onClick={() => play(uri, send)}
          />
        </span>
      )}
    </div>
  );
}

function ArtistCard({
  s = EN,
  artist,
  open,
  send,
}: {
  s?: GuiStrings;
  artist: ArtistInfo;
  open: OpenView;
  send: Send;
}) {
  return (
    <Card
      s={s}
      image={artist.image_url}
      title={artist.name}
      subtitle={s.artist}
      round
      onOpen={() => openArtist(artist, open, send)}
      onPlay={artist.uri ? () => play(artist.uri, send) : undefined}
    />
  );
}

function AlbumCard({
  s = EN,
  album,
  open,
  send,
}: {
  s?: GuiStrings;
  album: AlbumInfo;
  open: OpenView;
  send: Send;
}) {
  return (
    <Card
      s={s}
      image={album.image_url}
      title={album.name}
      subtitle={albumLine(album)}
      onOpen={() => openAlbum(album, open, send)}
      onPlay={album.uri ? () => play(album.uri, send) : undefined}
    />
  );
}

function PlaylistCard({
  s = EN,
  playlist,
  open,
  send,
}: {
  s?: GuiStrings;
  playlist: PlaylistInfo;
  open: OpenView;
  send: Send;
}) {
  const spotify = sourceOf(playlist.uri) === "Spotify";
  return (
    <Card
      s={s}
      image={playlist.image_url}
      title={playlist.name}
      subtitle={
        playlist.owner ? fmt(s.by_owner, { owner: playlist.owner }) : s.playlist
      }
      onOpen={() =>
        spotify
          ? open({
              page: "playlist",
              uri: playlist.uri,
              name: playlist.name,
              source: "Spotify",
            })
          : play(playlist.uri, send)
      }
      onPlay={() => play(playlist.uri, send)}
    />
  );
}

function ShowCard({
  s = EN,
  show,
  open,
}: {
  s?: GuiStrings;
  show: ShowInfo;
  open: OpenView;
}) {
  return (
    <Card
      s={s}
      image={show.image_url}
      title={show.name}
      subtitle={show.publisher || s.podcast}
      onOpen={() => {
        const view = showView(show);
        if (view) open(view);
      }}
    />
  );
}

const ResultTracks = memo(function ResultTracks({
  s = EN,
  tracks,
  full,
  liked,
  cursor,
  playingUri,
  onCursor,
  send,
}: {
  s?: GuiStrings;
  tracks: TrackInfo[];
  /// The Songs view: a numbered table with the album column.
  full: boolean;
  liked: string[];
  cursor: number;
  playingUri: string | null;
  onCursor: (index: number) => void;
  send: Send;
}) {
  const list = useRef<HTMLDivElement>(null);
  useLayoutEffect(() => {
    list.current
      ?.querySelector('[aria-selected="true"]')
      ?.scrollIntoView({ block: "nearest" });
  }, [cursor]);

  const playAt = useCallback(
    (index: number) => {
      const action = playRequest(tracks, index);
      if (action) send(action);
    },
    [tracks, send],
  );

  const onKeyDown = (event: KeyboardEvent<HTMLDivElement>) => {
    if (event.ctrlKey || event.metaKey || event.altKey) return;
    if (event.key === "Enter") {
      event.preventDefault();
      playAt(cursor);
      return;
    }
    if (event.key === "q") {
      event.preventDefault();
      const track = tracks[cursor];
      // The app refuses a station itself and says why.
      if (track) send({ QueueTrack: track });
      return;
    }
    const move = step(event.key, cursor, tracks.length, false);
    if (!move) return;
    event.preventDefault();
    onCursor(clampCursor(move.next, tracks.length));
  };

  const likedIds = new Set(liked);
  return (
    <div className={full ? "search-tracks full" : "search-tracks"}>
      {full && (
        <div className="search-row head" aria-hidden="true">
          <span className="n">#</span>
          <span>{s.title}</span>
          <span className="album">{s.album}</span>
          <span />
          <span className="time">
            <Glyph name="clock" />
          </span>
        </div>
      )}
      <div
        ref={list}
        role="listbox"
        aria-label={s.songs}
        aria-activedescendant={cursor >= 0 ? `search-${cursor}` : undefined}
        tabIndex={0}
        data-focus
        onKeyDown={onKeyDown}
      >
        {tracks.map((track, index) => {
          const now = playingUri !== null && track.uri === playingUri;
          const mine =
            track.id !== null &&
            (track.uri ?? "").startsWith("spotify:track:") &&
            likedIds.has(track.id);
          const showsLive =
            track.duration_ms === 0 &&
            (sourceOf(track.uri) !== "YouTube" || !track.is_playable);
          return (
            <div
              key={`${index}-${track.uri ?? track.name}`}
              id={`search-${index}`}
              role="option"
              aria-selected={index === cursor}
              className={now ? "search-row now" : "search-row"}
              onClick={() => onCursor(index)}
              onDoubleClick={() => playAt(index)}
            >
              {full && (
                <span className="n">
                  {now ? <Glyph name="play" size={12} /> : index + 1}
                </span>
              )}
              <span className="title">
                <span className="search-cover">
                  <Cover src={track.image_url} size={40} />
                  {/* Mouse only: focus stays on the listbox, and the row moves its cursor. */}
                  <span
                    className="search-play"
                    aria-hidden="true"
                    onClick={(event) => {
                      if (event.detail <= 1) playAt(index);
                    }}
                    onDoubleClick={stop}
                  >
                    <Glyph name="play" size={16} />
                  </span>
                </span>
                <span className="words">
                  <b>
                    {now && <span className="sr-only">{s.playing_label} </span>}
                    {track.name}
                  </b>
                  <span>{track.artists.join(", ")}</span>
                </span>
              </span>
              {full && <span className="album">{track.album}</span>}
              <span className="liked">
                {mine && (
                  <>
                    <Glyph name="heart" size={16} filled />
                    <span className="sr-only">{s.liked}</span>
                  </>
                )}
              </span>
              <span className="time">
                {track.duration_ms > 0 && clock(track.duration_ms)}
                {showsLive && s.live}
              </span>
            </div>
          );
        })}
      </div>
    </div>
  );
});
