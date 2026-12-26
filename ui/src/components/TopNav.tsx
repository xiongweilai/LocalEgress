import { useState } from "react";
import type { MouseEvent } from "react";
import { getCurrentWindow } from "@tauri-apps/api/window";
import { useI18n } from "../lib/i18n";
import type { MessageKey } from "../lib/i18n";

export type ViewId =
  | "overview"
  | "upstream"
  | "connections"
  | "rules"
  | "quality"
  | "adapters"
  | "checks"
  | "settings";

export const NAV_ITEMS: { id: ViewId; label: MessageKey; icon: string }[] = [
  { id: "overview", label: "nav.overview", icon: "M4 11l6-6 6 6M6 10v7h8v-7" },
  { id: "upstream", label: "nav.upstream", icon: "M4 8h10M4 12h6M4 16h10" },
  { id: "connections", label: "nav.connections", icon: "M5 7l6 5-6 5M12 7l6 5-6 5" },
  { id: "rules", label: "nav.rules", icon: "M4 6h12M4 12h8M4 18h12" },
  { id: "quality", label: "nav.quality", icon: "M3 16l3.5-6 3.5 4 3.5-8 3.5 6" },
  { id: "adapters", label: "nav.adapters", icon: "M7 10h10v7H7zM10 7h4" },
  { id: "checks", label: "nav.checks", icon: "M6 11a3 3 0 1 1 6 0M7 15h4M8.5 18.5 11 16" },
  { id: "settings", label: "nav.settings", icon: "M6 6h12v12H6zM9 10h6M9 14h6" },
];

/**
 * Dragging a borderless window from an empty spot on the nav strip. Buttons are real controls, so a
 * press on one must not start a drag.
 */
function dragStrip(event: MouseEvent<HTMLElement>) {
  if (event.button !== 0) return;
  const target = event.target as HTMLElement | null;
  if (target?.closest("button")) return;
  void getCurrentWindow().startDragging();
}

/**
 * Horizontal navigation. The first destination (overview) is a house icon with a chevron beside it.
 * Off overview, tapping the house returns to overview and opens the banner; on overview, the house
 * toggles open/collapse just like the chevron. The banner never springs back on its own. On narrow
 * windows the open strip scrolls horizontally.
 */
export function TopNav({
  active,
  onSelect,
  labels,
}: {
  active: ViewId;
  onSelect: (id: ViewId) => void;
  labels: Record<ViewId, string>;
}) {
  const { t } = useI18n();
  const [open, setOpen] = useState(true);
  const [overview, ...rest] = NAV_ITEMS;
  const overviewActive = active === overview.id;
  // When the banner is collapsed, the active non-overview item still shows as an icon-only chip so the
  // current page cannot vanish from view.
  const activeRest = rest.find((item) => item.id === active);

  const toggle = () => setOpen((value) => !value);

  /**
   * Off overview: a tap first returns to overview and pulls the banner out. Once on overview, the
   * house acts as a plain toggle — it opens and collapses the banner like the arrow beside it.
   */
  const onHouse = () => {
    if (!overviewActive) {
      onSelect(overview.id);
      setOpen(true);
    } else {
      setOpen((value) => !value);
    }
  };

  const houseLabel = overviewActive ? (open ? t("nav.collapse") : t("nav.expand")) : labels[overview.id];

  return (
    <nav
      data-tauri-drag-region
      onMouseDown={dragStrip}
      className="flex items-center gap-1.5 overflow-x-auto px-4 pb-2"
    >
      <div className="flex shrink-0 items-center gap-1.5">
        <button
          type="button"
          onClick={onHouse}
          aria-label={houseLabel}
          title={houseLabel}
          aria-current={overviewActive ? "page" : undefined}
          className={[
            "inline-flex h-[38px] min-w-[38px] items-center justify-center rounded-full px-2.5 transition-colors duration-150 ease-out",
            overviewActive ? "nav-active" : "text-muted hover:bg-hover hover:text-ink",
          ].join(" ")}
        >
          <svg
            width="19"
            height="19"
            viewBox="0 0 20 20"
            fill="none"
            aria-hidden
            className="opacity-85"
          >
            <path
              d={overview.icon}
              stroke="currentColor"
              strokeWidth="1.6"
              strokeLinecap="round"
              strokeLinejoin="round"
            />
          </svg>
        </button>
        <button
          type="button"
          onClick={toggle}
          aria-label={open ? t("nav.collapse") : t("nav.expand")}
          aria-expanded={open}
          className="flex h-[32px] w-[30px] items-center justify-center rounded-full text-muted transition-colors duration-150 ease-out hover:bg-hover hover:text-ink"
        >
          <svg width="17" height="17" viewBox="0 0 16 16" fill="none" aria-hidden>
            <path
              d={
                open
                  ? "M13.5 8h-11M6.5 3.5L2.5 8l4 4.5"
                  : "M2.5 8h11M9.5 3.5L13.5 8l-4 4.5"
              }
              stroke="currentColor"
              strokeWidth="1.8"
              strokeLinecap="round"
              strokeLinejoin="round"
            />
          </svg>
        </button>
      </div>

      {open
        ? rest.map((item) => {
            const isActive = item.id === active;
            return (
              <button
                key={item.id}
                type="button"
                onClick={() => onSelect(item.id)}
                aria-current={isActive ? "page" : undefined}
                className={[
                  "inline-flex h-[32px] shrink-0 items-center gap-2 whitespace-nowrap rounded-[10px] px-3 text-[12.5px] transition-colors duration-150 ease-out",
                  isActive ? "nav-active" : "text-muted hover:bg-hover hover:text-ink",
                ].join(" ")}
              >
                <svg
                  width="15"
                  height="15"
                  viewBox="0 0 20 20"
                  fill="none"
                  aria-hidden
                  className="shrink-0 opacity-70"
                >
                  <path
                    d={item.icon}
                    stroke="currentColor"
                    strokeWidth="1.3"
                    strokeLinecap="round"
                    strokeLinejoin="round"
                  />
                </svg>
                <span>{labels[item.id]}</span>
              </button>
            );
          })
        : activeRest
          ? (
              <button
                key={activeRest.id}
                type="button"
                onClick={() => setOpen(true)}
                aria-label={labels[activeRest.id]}
                title={labels[activeRest.id]}
                aria-current="page"
                className="nav-active inline-flex h-[32px] min-w-[32px] shrink-0 items-center justify-center gap-1.5 rounded-[10px] px-2.5 text-[12.5px]"
              >
                <svg
                  width="15"
                  height="15"
                  viewBox="0 0 20 20"
                  fill="none"
                  aria-hidden
                  className="shrink-0 opacity-90"
                >
                  <path
                    d={activeRest.icon}
                    stroke="currentColor"
                    strokeWidth="1.3"
                    strokeLinecap="round"
                    strokeLinejoin="round"
                  />
                </svg>
                <span>{labels[activeRest.id]}</span>
              </button>
            )
          : null}
    </nav>
  );
}
