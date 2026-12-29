import { useI18n } from "../lib/i18n";
import type { MessageKey } from "../lib/i18n";

/**
 * H2/H3: all five zones are built. The "下一步再做，导航预留" placeholder and the core-management
 * placeholder chip are gone; the one-step layout rollback remains until the first real-machine
 * acceptance of the five-zone layout.
 */
export type ZoneId = "status" | "checklist" | "relay" | "core" | "settings";

export const ZONES: { id: ZoneId; label: MessageKey }[] = [
  { id: "status", label: "zone.nav.status" },
  { id: "checklist", label: "zone.nav.checklist" },
  { id: "relay", label: "zone.nav.relay" },
  { id: "core", label: "zone.nav.core" },
  { id: "settings", label: "zone.nav.settings" },
];

export function ZoneNav({
  active,
  onSelect,
  onRollback,
}: {
  active: ZoneId;
  onSelect: (id: ZoneId) => void;
  /** H3 step one: every step can roll back to the previous layout (the old nav + views). */
  onRollback: () => void;
}) {
  const { t } = useI18n();
  return (
    <div data-layout="zones" className="relative z-[1] shrink-0 border-b border-[var(--stroke)] px-4 pb-2">
      <div className="flex flex-wrap items-center gap-1.5" data-tauri-drag-region>
        {ZONES.map((zone) => {
          const isActive = zone.id === active;
          const label = t(zone.label);
          return (
            <button
              key={zone.id}
              type="button"
              onClick={() => onSelect(zone.id)}
              aria-current={isActive ? "page" : undefined}
              title={label}
              className={[
                "inline-flex h-[34px] shrink-0 items-center gap-2 whitespace-nowrap rounded-[10px] px-3.5 text-[12.5px] transition-colors duration-150 ease-out",
                isActive ? "nav-active" : "text-muted hover:bg-hover hover:text-ink",
              ].join(" ")}
            >
              <span>{label}</span>
            </button>
          );
        })}
        <button
          type="button"
          onClick={onRollback}
          title={t("zone.rollback")}
          className="ml-auto inline-flex h-[30px] items-center rounded-[10px] px-2.5 text-[11.5px] text-faint transition-colors hover:bg-hover hover:text-ink"
        >
          {t("zone.rollback")}
        </button>
      </div>
      <div className="mt-1 flex items-center gap-2 pl-1 text-[11px] text-faint">
        <span>{t("zone.checklist.projection")}</span>
      </div>
    </div>
  );
}
