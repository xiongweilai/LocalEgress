import type { MouseEvent } from "react";
import { getCurrentWindow } from "@tauri-apps/api/window";
import { hideWindow } from "../lib/ipc";
import { useI18n } from "../lib/i18n";
import { IconButton } from "./Primitives";

/**
 * Dragging a borderless window.
 *
 * `data-tauri-drag-region` alone was not enough: on the very first frame after the window opens, WebView2 has
 * not finished laying out the strip, so the attribute's hit region is stale and the bar refuses to move until
 * the window is resized once. The header therefore carries an explicit `onMouseDown` that starts the drag
 * itself — left button only, and never for a real control — so dragging works on frame one.
 *
 * The attribute is kept on the bar as well: it costs nothing and lets the compositor treat the strip as
 * draggable (double-click to maximise keeps working). The two cannot fight each other, because the handler
 * only *requests* a drag on the same mousedown the region would have used.
 */
function dragWindow(event: MouseEvent<HTMLElement>) {
  if (event.button !== 0) return;
  const target = event.target as HTMLElement | null;
  // Buttons inside the bar are controls: a drag must not swallow their click.
  if (target?.closest("button")) return;
  void getCurrentWindow().startDragging();
}

export function TitleBar({ subtitle }: { subtitle: string }) {
  const { t } = useI18n();
  return (
    <header
      data-tauri-drag-region
      onMouseDown={dragWindow}
      className="flex h-[44px] w-full shrink-0 select-none items-center justify-between pl-4 pr-1.5"
    >
      <div className="pointer-events-none flex min-w-0 items-baseline gap-2.5">
        <span className="text-[12.5px] font-medium tracking-[0.01em] text-ink">LocalEgress</span>
        <span className="truncate text-[11.5px] tabular-nums text-faint">{subtitle}</span>
      </div>
      <div className="pointer-events-auto flex items-center gap-0.5">
        <IconButton title={t("titlebar.minimize")} onClick={() => void hideWindow()}>
          <svg width="13" height="13" viewBox="0 0 13 13" fill="none" aria-hidden>
            <path d="M2.5 6.5h8" stroke="currentColor" strokeWidth="1.2" strokeLinecap="round" />
          </svg>
        </IconButton>
        <IconButton title={t("titlebar.close")} onClick={() => void hideWindow()}>
          <svg width="13" height="13" viewBox="0 0 13 13" fill="none" aria-hidden>
            <path
              d="M3.4 3.4l6.2 6.2m0-6.2L3.4 9.6"
              stroke="currentColor"
              strokeWidth="1.2"
              strokeLinecap="round"
            />
          </svg>
        </IconButton>
      </div>
    </header>
  );
}
