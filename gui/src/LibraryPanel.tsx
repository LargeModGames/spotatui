import { EN, type GuiStrings, fmt, tabLabel, sourceLabel } from "./i18n";
import {
  memo,
  useCallback,
  useEffect,
  useLayoutEffect,
  useMemo,
  useRef,
  useState,
  type KeyboardEvent,
  type MouseEvent,
  type ReactNode,
  type SyntheticEvent,
} from "react";
import { createPortal } from "react-dom";
import { isSignedOut, libraryKey } from "./accountModel";
import type { Action } from "./bindings/Action";
import type { ArtistInfo } from "./bindings/ArtistInfo";
import type { PlaylistSyncPayload } from "./bindings/PlaylistSyncPayload";
import type { ShowInfo } from "./bindings/ShowInfo";
import type { Source } from "./bindings/Source";
import type { SourcePayload } from "./bindings/SourcePayload";
import type { SourcePlaylists } from "./bindings/SourcePlaylists";
import type { SidebarPlaylistOrder } from "./bindings/SidebarPlaylistOrder";
import { pageStorage } from "./commandModel";
import { ConfirmDialog } from "./ConfirmDialog";
import { accountKind, isAccountSource } from "./format";
import { unmatchedTotal } from "./healthModel";
import { Glyph } from "./Icon";
import {
  ALBUM_SORTS,
  albumSorts,
  ARTIST_SORTS,
  artistSorts,
  createPlaylistAction,
  createsPlaylists,
  focusAfterAsk,
  libraryTree,
  matchesFilter,
  loadExpanded,
  nearEnd,
  openRow,
  playlistMenuItems,
  playlistRemoval,
  playlistsFor,
  removePlaylist,
  saveExpanded,
  songCount,
  sortAlbums,
  sortArtists,
  sortChoice,
  libraryPager,
  wantsNextPage,
  type PlaylistMenuTarget,
  type PlaylistRemovalTarget,
  removalTarget,
  removalText,
  type SidebarRow,
  type TreeRow,
} from "./libraryModel";
import "./LibraryPanel.css";
import type { OpenView, View } from "./nav";
import { PlaylistNameDialog } from "./PlaylistNameDialog";
import { MenuList } from "./TrackMenu";
import { Cover } from "./ui";
import { SignInCard } from "./YouTubeMusic";

type Filter = "Playlists" | "Albums" | "Artists" | "Podcasts";

/** The lists of a source: an account has more than playlists, and YouTube Music needs its sign-in for them. */
function libraryFilters(active: Source | null, signedOut: boolean): Filter[] {
  if (isAccountSource(active) && !signedOut)
    return ["Playlists", "Albums", "Artists", "Podcasts"];
  return ["Playlists"];
}

type Point = { x: number; y: number };

/** Opens a row's menu at a window point; `opener` takes the focus back afterwards. */
type OpenMenu = (
  target: PlaylistMenuTarget,
  at: Point,
  opener: HTMLElement,
) => void;

/** True when a library row's URI matches the playing context. */
export function playsFrom(
  uri: string | null,
  playingContext: string | null | undefined,
): boolean {
  return uri !== null && uri !== "" && uri === playingContext;
}

/** The left "Your Library" panel; memoized, so the shell's playback ticks skip it. */
export const LibraryPanel = memo(function LibraryPanel({
  s = EN,
  playlists,
  artists,
  source,
  sync,
  view,
  open,
  send,
  albumSort,
  artistSort,
  loggedOut = false,
  errorRev = null,
  playingContext = null,
}: {
  s?: GuiStrings;
  playlists: SourcePlaylists | null;
  /** The followed artists; null before the library channel arrived. */
  artists: ArtistInfo[] | null;
  source: SourcePayload | null;
  sync: PlaylistSyncPayload | null;
  /** The view the main panel shows, to mark the open row. */
  view: View;
  open: OpenView;
  send: (action: Action) => void;
  /** The saved albums' sort until the user picks one here. */
  albumSort?: string | null;
  /** The followed artists' sort until the user picks one here. */
  artistSort?: string | null;
  /** True when the server says the shown library has no session. */
  loggedOut?: boolean;
  /** The revision of the live error status; null without one. */
  errorRev?: number | null;
  /** The currently playing context URI, to mark the playing row. */
  playingContext?: string | null;
}) {
  const active = source?.active ?? null;
  const provider = isAccountSource(active) ? active : null;
  const account = source?.youtube_music ?? null;
  const library = useMemo(() => libraryKey(source), [source]);
  const [chosen, setChosen] = useState<{
    library: number | null;
    filter: Filter;
  }>({ library, filter: "Playlists" });
  const [needle, setNeedle] = useState("");
  // Another library has not loaded the chosen list, so it starts at the playlists.
  const filter =
    provider && chosen.library === library ? chosen.filter : "Playlists";
  const [albumPick, setAlbumPick] = useState<string | null>(null);
  const [artistPick, setArtistPick] = useState<string | null>(null);
  const albumOrder = sortChoice(ALBUM_SORTS, albumPick ?? albumSort);
  const artistOrder = sortChoice(ARTIST_SORTS, artistPick ?? artistSort);
  const [expanded, setExpanded] = useState(() => loadExpanded(pageStorage()));
  const [naming, setNaming] = useState<string | null>(null);
  const [menu, setMenu] = useState<
    | (PlaylistMenuTarget & {
        at: Point;
        opener: HTMLElement;
      })
    | null
  >(null);
  const [asking, setAsking] = useState<{
    removal: PlaylistRemovalTarget;
    opener: HTMLElement;
  } | null>(null);
  // A question about a playlist of one library must not act on the next one.
  const [askedIn, setAskedIn] = useState(library);
  if (askedIn !== library) {
    setAskedIn(library);
    setMenu(null);
    setAsking(null);
  }
  const createButton = useRef<HTMLButtonElement>(null);
  const rowsBox = useRef<HTMLDivElement>(null);
  // One first-page read after the pointer or keyboard settles. Another list
  // or an opened page cancels it.
  const highlighted = useRef<string | null>(null);
  const prefetchTimer = useRef<number | undefined>(undefined);
  useEffect(
    () => () => window.clearTimeout(prefetchTimer.current),
    [library, playlists, needle, filter, view],
  );
  const highlight = (uri: string | null) => {
    if (uri === highlighted.current) return;
    highlighted.current = uri;
    window.clearTimeout(prefetchTimer.current);
    if (uri && active === "YouTubeMusic")
      prefetchTimer.current = window.setTimeout(
        () => send({ PrefetchPlaylist: uri }),
        200,
      );
  };
  // The open playlist is loaded already.
  const settle = (event: SyntheticEvent) =>
    highlight(
      (event.target as Element).closest<HTMLElement>(
        "[data-playlist-uri]:not([aria-current])",
      )?.dataset.playlistUri ?? null,
    );
  const askedFor = useRef<unknown>(null);
  const pinFocus = useRef<{
    uri: string;
    pinned: boolean;
    opener: HTMLElement;
    index: number;
    playlists: SourcePlaylists | null;
  } | null>(null);

  // Moving or removing a pin can blur even a keyed row. Restore after the
  // library push commits, unless the user has moved to another control.
  useLayoutEffect(() => {
    const pending = pinFocus.current;
    if (!pending) return;
    if (!provider || filter !== "Playlists") {
      pinFocus.current = null;
      return;
    }
    if (
      playlists === pending.playlists ||
      playlists?.pinned.includes(pending.uri) !== pending.pinned
    )
      return;
    pinFocus.current = null;
    if (
      document.activeElement !== document.body &&
      document.activeElement !== pending.opener
    )
      return;
    const rows = [
      ...(rowsBox.current?.querySelectorAll<HTMLElement>(
        "button.library-row",
      ) ?? []),
    ];
    const target = rows.includes(pending.opener)
      ? pending.opener
      : (rows.find((row) => row.dataset.playlistUri === pending.uri) ??
        rows[Math.min(pending.index, rows.length - 1)] ??
        rowsBox.current);
    target?.focus();
  }, [provider, filter, playlists]);

  // Each pick refetches the first page, so new saves and follows show.
  const choose = (next: Filter) => {
    setChosen({ library, filter: next });
    askedFor.current = null;
    if (next !== "Playlists") send({ OpenLibrary: next });
  };
  const signedOut = isSignedOut(source);
  const filters = libraryFilters(active, signedOut);
  const compiled = source?.compiled ?? [];

  const pager = libraryPager(filter, playlists);
  const pageTarget = pager?.target ?? null;
  const pageList = pager?.list;
  const pageMore = pager?.more ?? false;
  // A failed fetch pushes only an error status, so the next scroll may ask again.
  useEffect(() => {
    if (errorRev !== null) {
      askedFor.current = null;
      pinFocus.current = null;
    }
  }, [errorRev]);
  const nextPage = useCallback(() => {
    const box = rowsBox.current;
    if (!pageTarget || !box) return;
    if (!wantsNextPage(nearEnd(box), pageMore, pageList, askedFor.current))
      return;
    askedFor.current = pageList;
    send({ LoadMore: pageTarget });
  }, [pageTarget, pageMore, pageList, send]);
  // A landed page that still leaves the list short of the end asks for the next one.
  useEffect(() => nextPage(), [nextPage]);

  const savedAlbums = playlists?.saved_albums;
  const albums = useMemo(
    () =>
      filter === "Albums" && savedAlbums
        ? sortAlbums(savedAlbums, albumOrder)
        : [],
    [filter, savedAlbums, albumOrder],
  );
  const sortedArtists = useMemo(
    () =>
      filter === "Artists" && artists ? sortArtists(artists, artistOrder) : [],
    [filter, artists, artistOrder],
  );
  const links = sync?.links;
  const unmatched = useMemo(() => unmatchedTotal(links ?? []), [links]);

  const toggle = useCallback(
    (uri: string) => {
      const next = new Set(expanded);
      if (!next.delete(uri)) next.add(uri);
      setExpanded(next);
      saveExpanded(pageStorage(), next);
    },
    [expanded],
  );
  const openMenu: OpenMenu = useCallback(
    (target, at, opener) => setMenu({ ...target, at, opener }),
    [],
  );
  const closeAsk = (confirmed: boolean) => {
    if (asking)
      focusAfterAsk(confirmed, asking.opener, [
        createButton.current,
        rowsBox.current,
      ])?.focus();
    setAsking(null);
  };
  const closeNaming = () => {
    setNaming(null);
    createButton.current?.focus();
  };

  return (
    <nav className="library-panel" aria-label={s.your_library}>
      <header className="library-head">
        <h2>
          <Glyph name="library" size={22} />
          {s.your_library}
        </h2>
        <div className="library-tools">
          {createsPlaylists(active) && !signedOut && (
            <button
              ref={createButton}
              type="button"
              className="library-create"
              aria-label={s.create_playlist}
              title={s.create_playlist}
              onClick={() => setNaming("")}
            >
              <Glyph name="plus" size={18} />
            </button>
          )}
          {active && compiled.length > 1 && (
            <SourceSelect
              s={s}
              active={active}
              compiled={compiled}
              send={send}
            />
          )}
        </div>
      </header>
      {active === "Spotify" && loggedOut && <SpotifyLogin s={s} send={send} />}
      {signedOut && account && (
        <SignInCard s={s} account={account} send={send} />
      )}
      <div className="library-filters" role="group" aria-label={s.show}>
        {filters.map((name) => (
          <button
            key={name}
            type="button"
            aria-pressed={name === filter}
            onClick={() => choose(name)}
          >
            {tabLabel(name, s)}
          </button>
        ))}
      </div>
      {filter === "Playlists" && (
        <input
          type="search"
          className="library-find"
          aria-label={s.filter_your_library}
          placeholder={s.filter}
          autoComplete="off"
          value={needle}
          onChange={(event) => setNeedle(event.target.value)}
        />
      )}
      {filter === "Albums" && (
        <SortSelect
          label={s.sort_albums}
          options={albumSorts(s)}
          value={albumOrder}
          onChange={setAlbumPick}
        />
      )}
      {filter === "Playlists" && provider && !loggedOut && (
        <PlaylistSortSelect
          s={s}
          source={provider}
          order={playlists?.playlist_sidebar_order ?? "spotify"}
          send={send}
        />
      )}
      {filter === "Artists" && (
        <SortSelect
          label={s.sort_artists}
          options={artistSorts(s)}
          value={artistOrder}
          onChange={setArtistPick}
        />
      )}
      <div
        className="library-rows"
        ref={rowsBox}
        tabIndex={-1}
        onScroll={nextPage}
        onMouseOver={settle}
        onMouseLeave={() => highlight(null)}
        onFocus={settle}
        onBlur={() => highlight(null)}
      >
        {filter === "Playlists" && (
          <PlaylistRows
            s={s}
            needle={needle}
            playlists={playlists}
            source={active}
            loggedOut={loggedOut}
            unmatched={unmatched}
            view={view}
            open={open}
            send={send}
            expanded={expanded}
            onToggle={toggle}
            onMenu={openMenu}
            playingContext={playingContext}
          />
        )}
        {filter === "Albums" &&
          (albums.length ? (
            albums.map((album, index) => (
              <Row
                s={s}
                key={`${index}-${album.id ?? album.name}`}
                cover={<Cover src={album.image_url} size={48} />}
                title={album.name}
                subline={
                  album.artists.length
                    ? fmt(s.album_by, {
                        artists: album.artists.map((a) => a.name).join(", "),
                      })
                    : s.album
                }
                current={view.page === "album" && view.id === album.id}
                playing={playsFrom(album.uri, playingContext)}
                onClick={
                  album.id
                    ? () => open({ page: "album", id: album.id ?? "" })
                    : undefined
                }
              />
            ))
          ) : (
            <p className="library-empty">{s.no_saved_albums}</p>
          ))}
        {filter === "Artists" &&
          (artists === null ? (
            <p className="library-empty">{s.loading_artists}</p>
          ) : artists.length === 0 ? (
            <p className="library-empty">{s.no_followed_artists}</p>
          ) : (
            sortedArtists.map((artist, index) => (
              <Row
                s={s}
                key={`${index}-${artist.id ?? artist.name}`}
                cover={
                  <Cover
                    src={artist.image_url}
                    size={48}
                    round
                    fallback="user"
                  />
                }
                title={artist.name}
                subline={s.artist}
                current={view.page === "artist" && view.id === artist.id}
                onClick={
                  artist.id
                    ? () =>
                        open({
                          page: "artist",
                          id: artist.id ?? "",
                          name: artist.name,
                        })
                    : undefined
                }
              />
            ))
          ))}
        {filter === "Podcasts" && (
          <ShowRows
            s={s}
            shows={playlists?.saved_shows ?? []}
            view={view}
            open={open}
          />
        )}
      </div>
      {menu &&
        createPortal(
          <MenuList
            label={menu.name}
            groups={[playlistMenuItems(menu, s)]}
            at={menu.at}
            run={(entry) => {
              if (entry.id === "remove-library" && menu.removal)
                setAsking({ removal: menu.removal, opener: menu.opener });
              else if (entry.kind === "action") {
                if (entry.id === "pin-playlist") {
                  const rows = [
                    ...(rowsBox.current?.querySelectorAll<HTMLElement>(
                      "button.library-row",
                    ) ?? []),
                  ];
                  pinFocus.current = {
                    uri: menu.uri,
                    pinned: !menu.pinned,
                    opener: menu.opener,
                    index: Math.max(0, rows.indexOf(menu.opener)),
                    playlists,
                  };
                }
                send(entry.action);
                if (menu.opener.isConnected) menu.opener.focus();
              }
              setMenu(null);
            }}
            onClose={() => {
              if (menu.opener.isConnected) menu.opener.focus();
              setMenu(null);
            }}
            root
          />,
          document.body,
        )}
      {asking &&
        createPortal(
          <PlaylistRemovalDialog
            s={s}
            target={asking.removal}
            onConfirm={() => {
              removePlaylist(asking.removal, view, send, open);
              closeAsk(true);
            }}
            onCancel={() => closeAsk(false)}
          />,
          document.body,
        )}
      {naming !== null &&
        createPortal(
          <PlaylistNameDialog
            s={s}
            name={naming}
            onName={setNaming}
            onCreate={(name) => {
              const action = createPlaylistAction(active, name);
              if (action) send(action);
              closeNaming();
            }}
            onCancel={closeNaming}
          />,
          document.body,
        )}
    </nav>
  );
});

/** Starts the device login; the server answers with the pairing code in the status line. */
export function SpotifyLogin({
  s = EN,
  send,
}: {
  s?: GuiStrings;
  send: (action: Action) => void;
}) {
  return (
    <div className="library-login">
      <p>{s.spotify_not_connected}</p>
      <button type="button" onClick={() => send({ SelectSource: "Spotify" })}>
        {s.spotify_login}
      </button>
    </div>
  );
}

/** The sort picker above the library rows. */
export function PlaylistSortSelect({
  s = EN,
  source = "Spotify",
  order,
  send,
}: {
  s?: GuiStrings;
  /** Names the provider's own order. */
  source?: Source;
  order: SidebarPlaylistOrder;
  send: (action: Action) => void;
}) {
  return (
    <SortSelect
      label={s.sort_playlists}
      options={[
        { value: "spotify", label: sourceLabel(source, s) },
        { value: "recently_played", label: s.sort_recently_played },
        { value: "name", label: s.sort_name },
      ]}
      value={order}
      onChange={(value) =>
        send({
          Sort: {
            context: "SidebarPlaylists",
            field:
              value === "spotify"
                ? "Default"
                : value === "recently_played"
                  ? "RecentlyPlayed"
                  : "Name",
          },
        })
      }
    />
  );
}

export function SortSelect({
  label,
  options,
  value,
  onChange,
}: {
  label: string;
  options: { value: string; label: string }[];
  value: string;
  onChange: (value: string) => void;
}) {
  return (
    <div className="library-sort">
      <select
        aria-label={label}
        value={value}
        onChange={(event) => onChange(event.target.value)}
      >
        {options.map((option) => (
          <option key={option.value} value={option.value}>
            {option.label}
          </option>
        ))}
      </select>
    </div>
  );
}

/** The saved podcast shows; a row opens its show page. */
export function ShowRows({
  s = EN,
  shows,
  view,
  open,
}: {
  s?: GuiStrings;
  shows: ShowInfo[];
  view: View;
  open: OpenView;
}) {
  if (shows.length === 0)
    return <p className="library-empty">{s.no_saved_podcasts}</p>;
  return shows.map((show, index) => (
    <Row
      s={s}
      key={`${index}-${show.id ?? show.name}`}
      cover={<Cover src={show.image_url} size={48} />}
      title={show.name}
      subline={
        show.publisher
          ? fmt(s.podcast_by, { publisher: show.publisher })
          : s.podcast
      }
      current={view.page === "show" && view.id === show.id}
      onClick={
        show.id
          ? () => open({ page: "show", id: show.id ?? "", name: show.name })
          : undefined
      }
    />
  ));
}

function NoMatches({ s, needle }: { s: GuiStrings; needle: string }) {
  return (
    <p className="library-empty" role="status">
      {fmt(s.no_library_matches, { query: needle.trim() })}
    </p>
  );
}

function canPin(source: Source | null, uri: string): boolean {
  return isAccountSource(source) && accountKind(uri) === "playlist";
}

/** Liked Songs, Recently played, the active source's playlists or stations, and Library health. */
export const PlaylistRows = memo(function PlaylistRows({
  s = EN,
  needle = "",
  playlists,
  source,
  loggedOut = false,
  unmatched,
  view,
  open,
  send,
  expanded,
  onToggle,
  onMenu,
  playingContext = null,
}: {
  s?: GuiStrings;
  needle?: string;
  playlists: SourcePlaylists | null;
  source: Source | null;
  loggedOut?: boolean;
  unmatched: number;
  view: View;
  open: OpenView;
  send: (action: Action) => void;
  /** The URIs of the open folders. */
  expanded: ReadonlySet<string>;
  onToggle: (uri: string) => void;
  onMenu: OpenMenu;
  /** The currently playing context URI, to mark the playing row. */
  playingContext?: string | null;
}) {
  const filtering = needle.trim() !== "";
  const tree = useMemo(
    () =>
      !filtering && playlists && isAccountSource(source) && playlists.folders
        ? libraryTree(
            playlists.folders,
            playlists.spotify,
            expanded,
            new Set(playlists.pinned),
          )
        : null,
    [expanded, filtering, playlists, source],
  );
  const all = useMemo(
    () => (!tree && playlists && source ? playlistsFor(playlists, source) : []),
    [tree, playlists, source],
  );
  // The navigation callback captures history. Keep clicks current without
  // changing every button when the selected or playing URI moves.
  const openLatest = useRef(open);
  useLayoutEffect(() => {
    openLatest.current = open;
  }, [open]);
  const pick = useCallback(
    (row: SidebarRow) => {
      if (!source) return;
      if (source === "Radio") {
        const action = openRow(source, row);
        if (action) send(action);
        return;
      }
      openLatest.current({
        page: "playlist",
        uri: row.uri,
        name: row.name,
        source,
      });
    },
    [send, source],
  );
  const removable =
    playlists &&
    (source === "YouTube" || (isAccountSource(source) && !loggedOut));
  const showMenu = useCallback(
    (row: SidebarRow, at: Point, opener: HTMLElement) => {
      const pinsEditable = canPin(source, row.uri);
      // Ownership checks scan the library. Only the opened row needs them.
      const removal = removable
        ? playlistRemoval(source, row, playlists, s)
        : null;
      onMenu(
        {
          uri: row.uri,
          name: row.name,
          pinned: row.pinned,
          pinsEditable,
          removal: removal ? removalTarget(removal) : null,
        },
        at,
        opener,
      );
    },
    [onMenu, playlists, removable, s, source],
  );
  const rows = filtering
    ? all.filter((row) => matchesFilter(needle, row.name))
    : all;

  const showLiked = matchesFilter(needle, s.liked_songs);
  const showRecent =
    isAccountSource(source) && matchesFilter(needle, s.recently_played);
  const showHealth = matchesFilter(needle, s.library_health);

  if (
    filtering &&
    rows.length === 0 &&
    !showLiked &&
    !showRecent &&
    !showHealth
  ) {
    return <NoMatches s={s} needle={needle} />;
  }
  // Keys retain row identity across sorting, including folder copies.
  const parents: string[] = [];
  const occurrences = new Map<string, number>();
  const treeKey = (item: TreeRow) => {
    parents.length = item.depth;
    const uri = item.kind === "folder" ? item.uri : item.row.uri;
    const path = JSON.stringify([...parents, uri]);
    if (item.kind === "folder") parents.push(uri);
    const occurrence = occurrences.get(path) ?? 0;
    occurrences.set(path, occurrence + 1);
    return `${path}:${occurrence}`;
  };
  const playlistRow = (row: SidebarRow, key: string, depth = 0) => (
    <PlaylistButton
      s={s}
      key={key}
      row={row}
      depth={depth}
      radio={source === "Radio"}
      current={view.page === "playlist" && view.uri === row.uri}
      playing={playsFrom(row.uri, playingContext)}
      pick={pick}
      menu={removable || canPin(source, row.uri) ? showMenu : undefined}
    />
  );
  return (
    <>
      {showLiked && (
        <Row
          s={s}
          cover={
            <span className="liked-tile" aria-hidden="true">
              <Glyph name="heart" size={20} filled />
            </span>
          }
          title={s.liked_songs}
          subline={s.playlist}
          current={view.page === "liked"}
          onClick={() => open({ page: "liked" })}
        />
      )}
      {showRecent && (
        <Row
          s={s}
          cover={
            <span className="recent-tile" aria-hidden="true">
              <Glyph name="clock" size={20} />
            </span>
          }
          title={s.recently_played}
          subline={s.listening_history}
          current={view.page === "recent"}
          onClick={() => open({ page: "recent" })}
        />
      )}
      {tree
        ? tree.map((item) => {
            const key = treeKey(item);
            return item.kind === "folder" ? (
              <FolderRow
                s={s}
                key={key}
                name={item.name}
                depth={item.depth}
                expanded={item.expanded}
                onToggle={() => onToggle(item.uri)}
              />
            ) : (
              playlistRow(item.row, key, item.depth)
            );
          })
        : rows.map((row) => playlistRow(row, row.uri))}
      {showHealth && (
        <Row
          s={s}
          cover={<Cover src={null} size={48} fallback="link" />}
          title={s.library_health}
          subline={
            unmatched > 0 ? (
              <span className="warn">
                {fmt(s.unmatched_count, { count: unmatched })}
              </span>
            ) : (
              s.playlist_sync
            )
          }
          current={view.page === "health"}
          onClick={() => open({ page: "health" })}
        />
      )}
    </>
  );
});

const indent = (depth: number) =>
  depth > 0 ? { paddingLeft: 8 + depth * 16 } : undefined;

const PlaylistButton = memo(function PlaylistButton({
  s,
  row,
  depth,
  radio,
  current,
  playing,
  pick,
  menu,
}: {
  s: GuiStrings;
  row: SidebarRow;
  depth: number;
  radio: boolean;
  current: boolean;
  playing: boolean;
  pick: (row: SidebarRow) => void;
  menu?: (row: SidebarRow, at: Point, opener: HTMLElement) => void;
}) {
  return (
    <Row
      s={s}
      cover={<Cover src={row.image} size={48} />}
      title={row.name}
      playlistUri={row.uri}
      subline={
        radio
          ? s.radio_station
          : row.count === null
            ? s.playlist
            : fmt(s.playlist_count, { count: songCount(row.count, s) })
      }
      current={current}
      playing={playing}
      pinned={row.pinned}
      depth={depth}
      onClick={() => pick(row)}
      onMenu={menu ? (at, opener) => menu(row, at, opener) : undefined}
    />
  );
});

/** A playlist folder: a disclosure button; the arrow keys open and close it too. */
function FolderRow({
  s = EN,
  name,
  depth,
  expanded,
  onToggle,
}: {
  s?: GuiStrings;
  name: string;
  depth: number;
  expanded: boolean;
  onToggle: () => void;
}) {
  const onKeyDown = (event: KeyboardEvent<HTMLButtonElement>) => {
    if (event.key !== (expanded ? "ArrowLeft" : "ArrowRight")) return;
    event.preventDefault();
    onToggle();
  };
  return (
    <button
      type="button"
      className="library-row library-folder"
      title={name}
      aria-expanded={expanded}
      style={indent(depth)}
      onClick={onToggle}
      onKeyDown={onKeyDown}
    >
      <span className="folder-tile" aria-hidden="true">
        <Glyph name="library" size={20} />
      </span>
      <span className="library-row-text">
        <span className="library-row-title">{name}</span>
        <span className="library-row-sub">{s.folder}</span>
      </span>
      <span className="folder-chevron" aria-hidden="true">
        <Glyph name="forward" size={16} />
      </span>
    </button>
  );
}

/** One compact row: the cover, the name and a gray subline. */
function Row({
  s = EN,
  cover,
  title,
  playlistUri,
  subline,
  current,
  playing = false,
  pinned = false,
  depth = 0,
  onClick,
  onMenu,
}: {
  s?: GuiStrings;
  cover: ReactNode;
  title: string;
  playlistUri?: string;
  subline: ReactNode;
  current: boolean;
  playing?: boolean;
  pinned?: boolean;
  depth?: number;
  /** Absent, the row cannot open anything. */
  onClick?: () => void;
  /** Absent, the row has no context menu. */
  onMenu?: (at: Point, opener: HTMLElement) => void;
}) {
  const onContextMenu = (event: MouseEvent<HTMLButtonElement>) => {
    if (!onMenu) return;
    event.preventDefault();
    onMenu({ x: event.clientX, y: event.clientY }, event.currentTarget);
  };
  const onKeyDown = (event: KeyboardEvent<HTMLButtonElement>) => {
    if (
      !onMenu ||
      !(event.key === "ContextMenu" || (event.shiftKey && event.key === "F10"))
    )
      return;
    event.preventDefault();
    const box = event.currentTarget.getBoundingClientRect();
    onMenu({ x: box.left + 16, y: box.bottom }, event.currentTarget);
  };
  const onMore = (event: MouseEvent<HTMLSpanElement>) => {
    const row = event.currentTarget.closest("button");
    if (!onMenu || !row) return;
    event.stopPropagation();
    const box = event.currentTarget.getBoundingClientRect();
    onMenu({ x: box.left, y: box.bottom }, row);
  };
  return (
    <button
      type="button"
      className={playing ? "library-row now" : "library-row"}
      data-playlist-uri={playlistUri}
      title={onMenu ? `${title}\n${s.row_menu_hint}` : title}
      aria-current={current ? "page" : undefined}
      aria-haspopup={onMenu ? "menu" : undefined}
      aria-keyshortcuts={onMenu ? "Shift+F10 ContextMenu" : undefined}
      style={indent(depth)}
      disabled={!onClick}
      onClick={onClick}
      onContextMenu={onMenu ? onContextMenu : undefined}
      onKeyDown={onMenu ? onKeyDown : undefined}
    >
      {cover}
      <span className="library-row-text">
        <span className="library-row-title">
          {playing && <span className="sr-only">{s.playing_prefix}</span>}
          {title}
        </span>
        <span className="library-row-sub">
          {pinned && (
            <>
              <span role="img" aria-label={s.pinned}>
                <Glyph name="pin" size={12} />
              </span>{" "}
            </>
          )}
          {subline}
        </span>
      </span>
      {playing && (
        <span className="library-playing" aria-hidden="true">
          <Glyph name="volume" size={16} />
        </span>
      )}
      {onMenu && (
        <span className="library-more" aria-hidden="true" onClick={onMore}>
          <Glyph name="more" size={16} />
        </span>
      )}
    </button>
  );
}

/** Display labels never become Source protocol tokens. */
export function SourceSelect({
  s = EN,
  active,
  compiled,
  send,
}: {
  s?: GuiStrings;
  active: Source;
  compiled: Source[];
  send: (action: Action) => void;
}) {
  return (
    <select
      className="library-source"
      aria-label={s.source}
      value={active}
      onChange={(event) => send({ SelectSource: event.target.value as Source })}
    >
      {compiled.map((choice) => (
        <option key={choice} value={choice}>
          {sourceLabel(choice, s)}
        </option>
      ))}
    </select>
  );
}

/** A pending question keeps its identity while the active language changes. */
export function PlaylistRemovalDialog({
  s = EN,
  target,
  onConfirm,
  onCancel,
}: {
  s?: GuiStrings;
  target: PlaylistRemovalTarget;
  onConfirm: () => void;
  onCancel: () => void;
}) {
  const text = removalText(target, s);
  return (
    <ConfirmDialog
      s={s}
      title={text.title}
      body={text.body}
      confirm={text.confirm}
      onConfirm={onConfirm}
      onCancel={onCancel}
    />
  );
}
