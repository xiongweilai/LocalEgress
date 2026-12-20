import { useEffect, useRef, useState } from "react";

export interface Rate {
  down: number;
  up: number;
  downHistory: number[];
  upHistory: number[];
}

/**
 * `GET /connections` reports cumulative byte counters, so a rate is a difference between two samples of
 * the same counter. Nothing here invents traffic: a missing sample, a counter that went backwards (core
 * restarted) or a timestamp that did not move all yield zero instead of a negative spike.
 */
export function useRate(
  live: { downloadTotal: number; uploadTotal: number } | null,
  capacity = 36,
): Rate {
  const [history, setHistory] = useState<{ down: number[]; up: number[] }>({ down: [], up: [] });
  const previous = useRef<{ at: number; down: number; up: number } | null>(null);

  useEffect(() => {
    if (!live) return;
    const now = Date.now();
    const last = previous.current;
    previous.current = { at: now, down: live.downloadTotal, up: live.uploadTotal };
    if (!last) return;
    const seconds = (now - last.at) / 1000;
    // Anything under a second is a re-read, not a sample: dividing a delta by 4 ms turns normal
    // traffic into a 200 MB/s spike that never happened.
    if (seconds < 0.9) return;
    const down = Math.max(0, live.downloadTotal - last.down) / seconds;
    const up = Math.max(0, live.uploadTotal - last.up) / seconds;
    setHistory((current) => ({
      down: [...current.down, down].slice(-capacity),
      up: [...current.up, up].slice(-capacity),
    }));
  }, [live, capacity]);

  const down = history.down.length > 0 ? history.down[history.down.length - 1] : 0;
  const up = history.up.length > 0 ? history.up[history.up.length - 1] : 0;
  return { down, up, downHistory: history.down, upHistory: history.up };
}
