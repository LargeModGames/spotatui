import { useEffect, useRef } from "react";
import type { Action } from "./bindings/Action";
import type { DiscoverPayload } from "./bindings/DiscoverPayload";
import { asksDiscover } from "./pagesModel";

/** Asks for the Discover shelves one time for each library, by its `libraryKey`. */
export function useAskDiscover(
  discover: DiscoverPayload | null,
  library: number | null,
  connected: boolean,
  active: boolean,
  send: (action: Action) => void,
): void {
  const asked = useRef<number | null | undefined>(undefined);
  useEffect(() => {
    // A drop can swallow the ask, so a reconnect may ask once more.
    if (!connected) asked.current = undefined;
    if (
      !active ||
      asked.current === library ||
      !asksDiscover(discover, connected)
    )
      return;
    asked.current = library;
    send({ OpenLibrary: "Discover" });
  }, [active, connected, discover, library, send]);
}
