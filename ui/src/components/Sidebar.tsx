import { useEffect } from "react";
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

const items: { id: ViewId; label: MessageKey; icon: string }[] = [
  { id: "overview", label: "nav.overview", icon: "M3 5h8v6H3zM3 13h8v6H3z" },
  { id: "upstream", label: "nav.upstream", icon: "M4 8h10M4 12h6M4 16h10" },
  { id: "connections", label: "nav.connections", icon: "M5 7l6 5-6 5M12 7l6 5-6 5" },
  { id: "rules", label: "nav.rules", icon: "M4 6h16M4 12h10M4 18h16" },
  { id: "quality", label: "nav.quality", icon: "M4 16l4-6 4 4 4-8 4 6" },
  { id: "adapters", label: "nav.adapters", icon: "M7 10h10v7H7zM10 7h4" },
  { id: "checks", label: "nav.checks", icon: "M6 11a3 3 0 1 1 6 0M7 15h4M8.5 18.5 11 16" },
  { id: "settings", label: "nav.settings", icon: "M6 6h12v12H6zM9 10h6M9 14h6" },
];

/**
 * The navigation is a floating bubble card, not a full-height rail. It opens from the title-bar
 * menu button and closes on an outside click, Esc, the close button, or after a view is chosen.
 */
export function Sidebar({
  active,
  onSelect,
  root,
  version,
  open,
  onClose,
}: {
  active: ViewId;
  onSelect: (id: ViewId) => void;
  root: string;
  version: string | null;
  open: boolean;
  onClose: () => void;
}) {
  const { t } = useI18n();

  useEffect(() => {
    if (!open) return;
    const onKey = (event: KeyboardEvent) => {
      if (event.key === "Escape") onClose();
    };
    document.addEventListener("keydown", onKey);
    return () => document.removeEventListener("keydown", onKey);
  }, [open, onClose]);

  if (!open) return null;

  return (
    <>
      <div
        className="menu-backdrop fixed inset-0 z-[5]"
        style={{ background: "var(--backdrop)" }}
        onClick={onClose}
        aria-hidden
      />
      <aside
        className="menu-bubble fixed left-4 top-[60px] z-[6] flex w-60 flex-col overflow-hidden rounded-[20px] p-2.5"
        style={{
          background: "var(--nav-bg)",
          backdropFilter: "blur(16px)",
          boxShadow: "var(--shadow-hover)",
          border: "1px solid var(--nav-border)",
        }}
        role="menu"
      >
        <div className="flex items-center gap-2.5 px-3 pb-3 pt-2.5">
          <div
            className="flex h-[30px] w-[30px] items-center justify-center rounded-[10px] text-[12px] font-bold"
            style={{ background: "var(--ink)", color: "var(--bg)" }}
          >
            LE
          </div>
          <div className="text-[13.5px] font-semibold tracking-[0.01em]">LocalEgress</div>
          <button
            type="button"
            onClick={onClose}
            aria-label={t("common.cancel")}
            className="ml-auto flex h-7 w-7 items-center justify-center rounded-lg text-faint hover:bg-hover hover:text-ink"
          >
            <svg width="14" height="14" viewBox="0 0 14 14" fill="none" aria-hidden>
              <path
                d="M3.4 3.4l7.2 7.2m0-7.2L3.4 10.6"
                stroke="currentColor"
                strokeWidth="1.3"
                strokeLinecap="round"
              />
            </svg>
          </button>
        </div>

        <nav className="flex flex-col gap-0.5">
          {items.map((item) => {
            const isActive = item.id === active;
            return (
              <button
                key={item.id}
                type="button"
                role="menuitem"
                onClick={() => {
                  onSelect(item.id);
                  onClose();
                }}
                className={[
                  "flex h-10 items-center gap-3 rounded-[10px] px-3 text-left text-[13px] transition-colors duration-150 ease-out",
                  isActive ? "font-semibold" : "text-muted hover:bg-hover hover:text-ink",
                ].join(" ")}
                style={isActive ? { background: "var(--clay-soft)", color: "var(--clay)" } : undefined}
              >
                <svg
                  width="18"
                  height="18"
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
                <span>{t(item.label)}</span>
              </button>
            );
          })}
        </nav>

        <div
          className="mt-2 flex flex-col gap-1.5 border-t px-3 pb-2 pt-3"
          style={{ borderColor: "var(--nav-border)" }}
        >
          <div className="max-w-[200px] truncate text-[11px] text-muted" title={root}>
            {root}
          </div>
          <div className="text-[11px] tabular-nums text-faint">
            {version ? `v${version}` : t("nav.versionMissing")}
          </div>
        </div>
      </aside>
    </>
  );
}
