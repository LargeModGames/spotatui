import {
  createContext,
  useContext,
  useEffect,
  useRef,
  useState,
  useSyncExternalStore,
  type CSSProperties,
  type RefObject,
} from "react";
import "./Backdrop.css";
import {
  readRenderer,
  watchRenderer,
  type BackdropRenderer,
  type BackdropSurface,
} from "./backdropGpu";
import {
  bassOf,
  eased,
  FADE_SECONDS,
  NO_BACKDROP,
  softened,
  type BackdropLook,
} from "./backdropModel";
import { SAMPLE_SIZE, useCover, type CoverArt } from "./coverPalette";
import { useReducedMotion } from "./motion";
import type { WatchVisualizer } from "./PlayerBarVisualizer";

export interface BackdropScene {
  look: BackdropLook;
  playing: boolean;
  /** The Room hides the page and its backdrops. */
  covered: boolean;
  watch?: WatchVisualizer;
}

export const BackdropContext = createContext<BackdropScene>({
  look: NO_BACKDROP,
  playing: false,
  covered: false,
});

type Soft = Uint8ClampedArray<ArrayBuffer>;

/** Softened covers by their pixels: the window, the Room and the mini player show the same one. */
const soft = new WeakMap<Uint8ClampedArray, Soft>();

function softCover(pixels: Uint8ClampedArray): Soft {
  const made = soft.get(pixels) ?? softened(pixels);
  soft.set(pixels, made);
  return made;
}

/**
 * The colours of a cover, moving slowly behind its parent's content. The parent
 * keeps its own background until a cover is there, and without one.
 */
export function Backdrop({
  art,
  above = false,
}: {
  art: CoverArt | null;
  /** Lies on the Room, which covers the others. */
  above?: boolean;
}) {
  const { look } = useContext(BackdropContext);
  if (look.mode === "Off" || look.intensity === 0) return null;
  return <Layer art={art} above={above} />;
}

function Layer({ art, above }: { art: CoverArt | null; above: boolean }) {
  const { look, playing, covered, watch } = useContext(BackdropContext);
  const box = useRef<HTMLDivElement>(null);
  const visible = useVisible(box) && (above || !covered);
  const still = useReducedMotion();
  const renderer = useSyncExternalStore(watchRenderer, readRenderer);
  const pixels = useCover(art);
  const cover = pixels ? softCover(pixels) : null;

  const moving = look.mode === "Ambient" && playing && !still;
  return (
    <div
      ref={box}
      className="backdrop"
      data-shown={cover !== null && renderer !== undefined}
      style={{ "--backdrop-intensity": look.intensity } as CSSProperties}
      aria-hidden="true"
    >
      {renderer && (
        <Flowing
          renderer={renderer}
          cover={cover}
          visible={visible && cover !== null}
          moving={moving}
          instant={still}
          watch={look.audio ? watch : undefined}
        />
      )}
      {renderer === null && <Still cover={cover} instant={still} />}
    </div>
  );
}

/** Whether any part of the element shows in a visible window. */
function useVisible(element: RefObject<HTMLElement | null>): boolean {
  const [visible, setVisible] = useState(false);
  useEffect(() => {
    if (!element.current) return;
    let inside = false;
    const check = () => setVisible(inside && !document.hidden);
    const observer = new IntersectionObserver((entries) => {
      inside = entries[entries.length - 1].isIntersecting;
      check();
    });
    observer.observe(element.current);
    document.addEventListener("visibilitychange", check);
    return () => {
      observer.disconnect();
      document.removeEventListener("visibilitychange", check);
    };
  }, [element]);
  return visible;
}

function Flowing({
  renderer,
  cover,
  visible,
  moving,
  instant,
  watch,
}: {
  renderer: BackdropRenderer;
  cover: Soft | null;
  visible: boolean;
  moving: boolean;
  instant: boolean;
  watch?: WatchVisualizer;
}) {
  const canvas = useRef<HTMLCanvasElement>(null);
  const [surface, setSurface] = useState<BackdropSurface | null>(null);
  useEffect(() => {
    const element = canvas.current;
    const made = element && renderer.attach(element);
    if (!made) return;
    const observer = new ResizeObserver(([entry]) => {
      const { width, height } = entry.contentRect;
      if (width > 0 && height > 0) made.resize(width, height);
    });
    observer.observe(element);
    setSurface(made);
    return () => {
      observer.disconnect();
      renderer.detach(made);
      setSurface(null);
    };
  }, [renderer]);

  useEffect(() => surface?.see(visible), [surface, visible]);
  useEffect(() => renderer.move(moving), [renderer, moving]);
  useEffect(() => {
    if (cover) surface?.show(cover, instant);
  }, [surface, cover, instant]);
  useEffect(() => {
    if (!watch || !moving || !visible) return;
    return watch(({ payload, at }) => renderer.hear(bassOf(payload), at));
  }, [renderer, watch, moving, visible]);
  return <canvas ref={canvas} />;
}

/** The same colours without WebGPU: the small softened cover, stretched by the page. */
function Still({ cover, instant }: { cover: Soft | null; instant: boolean }) {
  const canvas = useRef<HTMLCanvasElement>(null);
  const shown = useRef<Soft | null>(null);
  useEffect(() => {
    const context = canvas.current?.getContext("2d");
    if (!context || !cover) return;
    const paint = (pixels: Soft) => {
      shown.current = pixels;
      context.putImageData(
        new ImageData(pixels, SAMPLE_SIZE, SAMPLE_SIZE),
        0,
        0,
      );
    };
    const from = shown.current;
    if (instant || !from) return paint(cover);
    const start = performance.now();
    let request = requestAnimationFrame(function step(now) {
      const time = (now - start) / 1000 / FADE_SECONDS;
      if (time >= 1) return paint(cover);
      const part = eased(Math.max(0, time));
      paint(from.map((value, at) => value + (cover[at] - value) * part));
      request = requestAnimationFrame(step);
    });
    return () => cancelAnimationFrame(request);
  }, [cover, instant]);
  return <canvas ref={canvas} width={SAMPLE_SIZE} height={SAMPLE_SIZE} />;
}
