import type { MouseEvent } from "react";
import { getCurrentWindow } from "@tauri-apps/api/window";
import { hideWindow } from "../lib/ipc";
import { useI18n } from "../lib/i18n";
import { useTheme } from "../lib/theme";
import type { ThemePref } from "../lib/theme";
import { IconButton } from "./Primitives";

/**
 * Dragging a borderless window.
 *
 * `data-tauri-drag-region` alone was not enough: on the very first frame after the window opens, WebView2 has
 * not finished laying out the strip, so the attribute's hit region is stale and the bar refuses to move until
 * the window is resized once. The header therefore carries an explicit `onMouseDown` that starts the drag
 * itself — left button only, and never for a real control — so dragging works on frame one.
 */
function dragWindow(event: MouseEvent<HTMLElement>) {
  if (event.button !== 0) return;
  const target = event.target as HTMLElement | null;
  // Buttons inside the bar are controls: a drag must not swallow their click.
  if (target?.closest("button")) return;
  void getCurrentWindow().startDragging();
}

const THEME_OPTIONS: { id: ThemePref; labelKey: "theme.light" | "theme.dark" | "theme.system" }[] = [
  { id: "light", labelKey: "theme.light" },
  { id: "dark", labelKey: "theme.dark" },
  { id: "system", labelKey: "theme.system" },
];

export function TitleBar({ subtitle, onToggleMenu }: { subtitle: string; onToggleMenu: () => void }) {
  const { t } = useI18n();
  const { theme, setTheme } = useTheme();

  return (
    <header
      data-tauri-drag-region
      onMouseDown={dragWindow}
      className="flex h-[52px] w-full shrink-0 select-none items-center justify-between pl-4 pr-1.5"
    >
      <div className="flex min-w-0 items-center gap-3">
        <button
          type="button"
          onClick={onToggleMenu}
          className="inline-flex h-[34px] items-center gap-2 rounded-full px-3.5 text-[12.5px] text-onclay transition-transform duration-300 ease-out hover:-translate-y-0.5"
          style={{ background: "var(--clay)", boxShadow: "0 4px 14px rgba(217,119,87,.28)" }}
        >
          <span className="flex h-[18px] w-[18px] items-center justify-center rounded-md bg-white/20 text-[10px] font-semibold">
            L
          </span>
          {t("shell.menu")}
        </button>
        <div className="pointer-events-none flex min-w-0 items-baseline gap-2.5">
          <span className="truncate text-[11.5px] tabular-nums text-faint">{subtitle}</span>
        </div>
      </div>

      <div className="pointer-events-auto flex items-center gap-1.5">
        <div
          className="inline-flex items-center gap-0.5 rounded-full p-[3px]"
          style={{ background: "var(--card)", boxShadow: "var(--shadow)" }}
        >
          {THEME_OPTIONS.map((option) => {
            const active = option.id === theme;
            return (
              <button
                key={option.id}
                type="button"
                onClick={() => setTheme(option.id)}
                className={[
                  "h-[26px] rounded-full px-3 text-[12px] transition-colors duration-150 ease-out",
                  active ? "font-semibold text-onclay" : "text-muted hover:text-ink",
                ].join(" ")}
                style={
                  active
                    ? { background: "var(--clay)", boxShadow: "0 4px 14px rgba(217,119,87,.28)" }
                    : undefined
                }
              >
                {t(option.labelKey)}
              </button>
            );
          })}
        </div>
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
