import { useEffect, useState } from "react";

/** Below this width the settings drawer covers the page instead of docking beside it (`styles.css`: the same 979 px). */
export const OVERLAY_QUERY = "(max-width: 979px)";

/** Whether a CSS media query matches now, following it as the window changes. */
export function useMedia(query: string): boolean {
  const [matches, setMatches] = useState(() => window.matchMedia(query).matches);
  useEffect(() => {
    const m = window.matchMedia(query);
    const on = () => setMatches(m.matches);
    on();
    m.addEventListener("change", on);
    return () => m.removeEventListener("change", on);
  }, [query]);
  return matches;
}
