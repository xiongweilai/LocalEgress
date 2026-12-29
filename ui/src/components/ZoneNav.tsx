import { useI18n } from "../lib/i18n";
import type { MessageKey } from "../lib/i18n";

/**
 * G5 (step one): the five-zone navigation skeleton from Rust核心评估与GUI重规划.md §3.2/3.3/3.5.
 *
 * Only the first two zones are built in this batch. The other three keep their place in the strip and
 * say so, so the layout cannot silently grow a different shape later. The core-management zone also
 * carries the placeholder where the dual-core switch entry belongs (本包不动，下一步).
 */
export type ZoneId = "status" | "checklist" | "relay" | "core" | "settings";

export const ZONES: { id: ZoneId; label: MessageKey; built: boolean }[] = [
  { id: "status", label: "zone.nav.status", built: true },
  { id: "checklist", label: "zone.nav.checklist", built: true },
  { id: "relay", label: "zone.nav.relay", built: false },
  { id: "core", label: "zone.nav.core", built: false },
  { id: "settings", label: "zone.nav.settings", built: false },
];

export function ZoneNav({
  active,
  onSelect,
  onRollback,
}: {
  active: ZoneId;
  onSelect: (id: ZoneId) => void;
  /** G5: every step can roll back to the previous layout (the old nav + views). */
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
              onClick={() => zone.built && onSelect(zone.id)}
              disabled={!zone.built}
              aria-current={isActive ? "page" : undefined}
              title={zone.built ? label : `${label} · ${t("zone.reserved")}`}
              className={[
                "inline-flex h-[34px] shrink-0 items-center gap-2 whitespace-nowrap rounded-[10px] px-3.5 text-[12.5px] transition-colors duration-150 ease-out",
                isActive && zone.built ? "nav-active" : zone.built ? "text-muted hover:bg-hover hover:text-ink" : "cursor-default text-faint opacity-60",
              ].join(" ")}
            >
              <span>{label}</span>
              {!zone.built ? <span className="text-[10px]">{t("zone.reserved")}</span> : null}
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
      {/* 双核切换入口在核心管理区的占位标注，本包不实现切换动作。 */}
      <div className="mt-1 flex items-center gap-2 pl-1 text-[11px] text-faint">
        <span>{t("zone.nav.core")}：</span>
        <span className="rounded border border-dashed border-[var(--stroke)] px-2 py-0.5">{t("zone.corePlaceholder")}</span>
        <span className="ml-auto">{t("zone.checklist.projection")}</span>
      </div>
    </div>
  );
}
