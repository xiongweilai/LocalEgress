import { useEffect, useState } from "react";

/**
 * Poll a reader on an interval without overlapping calls and without letting a slow or failing call
 * clear the last good value. `error` is surfaced instead of being swallowed.
 */
export function usePolled<T>(reader: () => Promise<T>, intervalMs: number) {
  const [value, setValue] = useState<T | null>(null);
  const [error, setError] = useState<string>("");
  useEffect(() => {
    // One flag per effect run. A shared ref would let a cancelled run see `true` again after the next
    // run started, and its in-flight answer would schedule a second timer: two pollers, one screen.
    let cancelled = false;
    let timer: number | undefined;
    let busy = false;

    const tick = async () => {
      if (cancelled || busy) return;
      busy = true;
      try {
        const next = await reader();
        if (!cancelled) {
          setValue(next);
          setError("");
        }
      } catch (err) {
        if (!cancelled) {
          setError(err instanceof Error ? err.message : String(err));
        }
      } finally {
        busy = false;
        if (!cancelled) {
          timer = window.setTimeout(tick, intervalMs);
        }
      }
    };

    void tick();
    return () => {
      cancelled = true;
      if (timer !== undefined) window.clearTimeout(timer);
    };
  }, [reader, intervalMs]);

  return { value, error };
}
