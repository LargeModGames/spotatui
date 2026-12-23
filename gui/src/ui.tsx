import { EN, type GuiStrings, fmt } from "./i18n";
import {
  Children,
  useLayoutEffect,
  useRef,
  useState,
  type MouseEvent,
  type ReactNode,
} from "react";
import { Backdrop } from "./Backdrop";
import { Glyph, type GlyphName } from "./Icon";

/** Cover art, or a quiet tile with an icon when there is no image. */
export function Cover({
  src,
  size,
  round = false,
  fallback = "music",
}: {
  src: string | null | undefined;
  /** Pixels; omitted, the cover fills its box. */
  size?: number;
  round?: boolean;
  fallback?: GlyphName;
}) {
  const style = size ? { width: size, height: size } : undefined;
  const className = round ? "cover-art round" : "cover-art";
  if (src)
    return (
      <img
        className={className}
        src={src}
        alt=""
        style={style}
        loading="lazy"
        // No cover behind the URL (a Subsonic track without art, a dead link): show the empty tile.
        onError={(event) => {
          event.currentTarget.removeAttribute("src");
          event.currentTarget.classList.add("empty");
        }}
      />
    );
  return (
    <div className={`${className} empty`} style={style} aria-hidden="true">
      <Glyph name={fallback} size={size ? Math.max(16, size / 3) : 32} />
    </div>
  );
}

/** The round accent play button of a page header or a card. */
export function PlayButton({
  label,
  playing = false,
  large = false,
  disabled = false,
  onClick,
}: {
  label: string;
  playing?: boolean;
  large?: boolean;
  disabled?: boolean;
  onClick: () => void;
}) {
  return (
    <button
      type="button"
      className={large ? "play-button large" : "play-button"}
      aria-label={label}
      disabled={disabled}
      onClick={inRow(() => onClick())}
    >
      <Glyph name={playing ? "pause" : "play"} size={large ? 24 : 20} />
    </button>
  );
}

/** A grid card: the cover, a title and a subtitle; the play button shows on hover. */
export function Card({
  s = EN,
  image,
  title,
  subtitle,
  round = false,
  onOpen,
  onPlay,
}: {
  s?: GuiStrings;
  image: string | null | undefined;
  title: string;
  subtitle: string;
  round?: boolean;
  onOpen: () => void;
  onPlay?: () => void;
}) {
  return (
    <div className="card">
      <button type="button" className="card-open" onClick={onOpen}>
        <span className="card-cover">
          <Cover
            src={image}
            round={round}
            fallback={round ? "user" : "music"}
          />
        </span>
        <span className="card-title" title={title}>
          {title}
        </span>
        <span className="card-subtitle">{subtitle}</span>
      </button>
      {onPlay && (
        <span className="card-play">
          <PlayButton
            label={fmt(s.play_named, { name: title })}
            onClick={onPlay}
          />
        </span>
      )}
    </div>
  );
}

/** A titled row of cards. */
export function Shelf({
  s = EN,
  title,
  children,
  oneRow = false,
  onMore,
  moreLabel = s.show_all,
}: {
  s?: GuiStrings;
  title: string;
  children: ReactNode;
  /** Render only the cards the first grid row holds, so no clipped card takes focus. */
  oneRow?: boolean;
  /** Opens the full list; given, the title row shows a `moreLabel` button. */
  onMore?: () => void;
  moreLabel?: string;
}) {
  const cards = useRef<HTMLDivElement>(null);
  const [columns, setColumns] = useState<number | null>(null);
  useLayoutEffect(() => {
    const grid = cards.current;
    if (!oneRow || !grid) return;
    const measure = () =>
      setColumns(
        getComputedStyle(grid).gridTemplateColumns.split(" ").filter(Boolean)
          .length,
      );
    measure();
    const observer = new ResizeObserver(measure);
    observer.observe(grid);
    return () => observer.disconnect();
  }, [oneRow]);
  const shown =
    oneRow && columns ? Children.toArray(children).slice(0, columns) : children;
  return (
    <section className="shelf" aria-label={title}>
      {onMore ? (
        <div className="shelf-head">
          <h2>{title}</h2>
          <button
            type="button"
            className="shelf-more"
            aria-label={`${moreLabel}: ${title}`}
            onClick={onMore}
          >
            {moreLabel}
          </button>
        </div>
      ) : (
        <h2>{title}</h2>
      )}
      <div ref={cards} className="shelf-cards">
        {shown}
      </div>
    </section>
  );
}

/** The gradient header of a list page: the cover, the kind, the title and a meta line. */
export function PageHeader({
  kind,
  title,
  image,
  round = false,
  tone = "neutral",
  meta,
}: {
  kind: string;
  title: string;
  image: string | null | undefined;
  round?: boolean;
  /** Picks the header gradient; an album gets its cover's colours over it. */
  tone?: "neutral" | "liked" | "album" | "artist" | "playlist";
  meta?: ReactNode;
}) {
  return (
    <header className={`page-header tone-${tone}`}>
      {tone === "album" && (
        <Backdrop art={image ? { key: image, src: image } : null} />
      )}
      <Cover
        src={image}
        size={192}
        round={round}
        fallback={round ? "user" : "music"}
      />
      <div className="page-header-text">
        <span className="page-kind">{kind}</span>
        <h1 title={title}>{title}</h1>
        {meta && <div className="page-meta">{meta}</div>}
      </div>
    </header>
  );
}

/** A click handler for a button inside a row: the row never sees the click. */
export function inRow(action: (event: MouseEvent<HTMLButtonElement>) => void) {
  return (event: MouseEvent<HTMLButtonElement>) => {
    event.stopPropagation();
    action(event);
  };
}

export function stop(event: MouseEvent) {
  event.stopPropagation();
}
