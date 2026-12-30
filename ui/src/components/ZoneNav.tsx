import { useI18n } from "../lib/i18n";
import type { MessageKey } from "../lib/i18n";

/**
 * v6.0: four destinations, each one a real place rather than a corridor.
 *
 * The five-zone layout of 5.x still buried connections, rules, upstream, adapters and the quality curve
 * inside a diagnostics subpage. This pass promotes every one of them to where a person would look for it:
 *
 *   1. 总览         — one solid card that answers "who runs the network / is it safe / what do I click".
 *   2. 连接与规则   — the live connection table and the rule editor, side by side.
 *   3. 检查与修复   — the seven-probe check table, the ten-row machine check and the repair center.
 *   4. 设置与系统   — settings on top, then upstream / adapters / core / quality / the export tools.
 *
 * Two levels at most: this bar plus, inside a zone, one row of small segment pills. The 5.x diagnostics
 * subpage is gone — every capability it held has a single home in one of the four zones above.
 */
export type ZoneId = "overview" | "link" | "repair" | "system";

export const ZONES: { id: ZoneId; label: MessageKey }[] = [
  { id: "overview", label: "zone.nav.overview" },
  { id: "link", label: "zone.nav.link" },
  { id: "repair", label: "zone.nav.repair" },
  { id: "system", label: "zone.nav.system" },
];

export function ZoneNav({
  active,
  onSelect,
}: {
  active: ZoneId;
  onSelect: (id: ZoneId) => void;
}) {
  const { t } = useI18n();
  return (
    <div
      data-layout="zones"
      className="atlas-topbar relative z-[2] shrink-0 px-6 py-2.5"
      data-tauri-drag-region
    >
      <div className="atlas-seg" role="tablist" aria-label={t("zone.nav.overview")}>
        {ZONES.map((zone) => {
          const isActive = zone.id === active;
          const label = t(zone.label);
          return (
            <button
              key={zone.id}
              type="button"
              role="tab"
              onClick={() => onSelect(zone.id)}
              aria-current={isActive ? "page" : undefined}
              aria-selected={isActive}
              title={label}
              className={`atlas-seg-btn ${isActive ? "is-on" : ""}`}
            >
              <span>{label}</span>
            </button>
          );
        })}
      </div>
    </div>
  );
}
