import type { MouseEvent } from "react";
import { getCurrentWindow } from "@tauri-apps/api/window";
import { hideWindow } from "../lib/ipc";
import { useI18n } from "../lib/i18n";
import { useTheme } from "../lib/theme";
import type { ThemePref } from "../lib/theme";
import { IconButton } from "./Primitives";
import { FluidOrb } from "./FluidOrb";
import type { OrbTone } from "./FluidOrb";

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

export function TitleBar({
  subtitle,
  version,
  orbTone = "idle",
  orbBusy = false,
}: {
  subtitle: string;
  version: string | null;
  /** v6.0 B3: the mark reports the machine itself — mint carried, rose conflict, grey standby. */
  orbTone?: OrbTone;
  orbBusy?: boolean;
}) {
  const { t } = useI18n();
  const { theme, setTheme } = useTheme();

  return (
    <header
      data-tauri-drag-region
      onMouseDown={dragWindow}
      className="flex h-[58px] w-full shrink-0 select-none items-center px-4"
    >
      {/* The sheet's topbar is one white pill inside the 1120 shell, not a full-width strip. */}
      <div
        data-tauri-drag-region
        className="mx-auto flex w-full max-w-[1120px] items-center justify-between gap-3 rounded-full border border-line bg-panel py-1.5 pl-3 pr-1.5"
        style={{ boxShadow: "var(--shadow)" }}
      >
        <div className="flex min-w-0 items-center gap-3">
          <FluidOrb tone={orbTone} busy={orbBusy} />
          <div className="flex min-w-0 items-baseline gap-2">
            <span className="truncate text-[14px] font-bold tracking-[-0.01em]">LocalEgress</span>
            <span
              className="shrink-0 rounded-full border border-line px-2 py-[2px] text-[11px] font-semibold tabular-nums text-muted"
              style={{ background: "var(--row-hover)" }}
            >
              {version ? `v${version}` : t("nav.versionMissing")}
            </span>
            {subtitle ? (
              <span className="hidden truncate text-[11px] tabular-nums text-faint sm:inline">{subtitle}</span>
            ) : null}
          </div>
        </div>

        <div className="pointer-events-auto flex shrink-0 items-center gap-1.5">
          <div
            className="inline-flex items-center gap-[2px] rounded-full border border-line p-[3px]"
            style={{ background: "var(--row-hover)" }}
          >
            {THEME_OPTIONS.map((option) => {
              const active = option.id === theme;
              return (
                <button
                  key={option.id}
                  type="button"
                  aria-pressed={active}
                  onClick={() => setTheme(option.id)}
                  className={[
                    "h-[26px] rounded-full px-3 text-[12px] transition-colors duration-150 ease-out",
                    active ? "seg-active font-semibold" : "text-muted hover:text-ink",
                  ].join(" ")}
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
      </div>
    </header>
  );
}
