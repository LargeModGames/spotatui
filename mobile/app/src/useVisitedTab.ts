import { useIsFocused } from 'expo-router';
import { useState } from 'react';

/** Native tabs mount together. Defer hidden screens without losing their state on later visits. */
export function useVisitedTab() {
  const focused = useIsFocused();
  const [visited, setVisited] = useState(focused);
  if (focused && !visited) setVisited(true);
  return focused || visited;
}
