import type { ConnectionsDto, RuleDto, SnapshotDto } from "../lib/ipc";
import { useI18n } from "../lib/i18n";
import type { Feedback } from "../App";
import { Connections } from "./Connections";
import { Rules } from "./Rules";

/**
 * v6.0 连接与规则 — the two things that used to live two clicks deep in the diagnostics subpage.
 *
 * 实时连接 keeps the whole 5.x implementation: per-process grouping, the five-second refresh, and the
 * right-click PROXY / DIRECT / REJECT / RESET switch that writes one rule for one image. 分流规则 keeps the
 * editor, the preview and the verified reload read-back. Nothing is re-implemented here; this file only
 * decides which of the two is on screen.
 */
export type LinkTab = "connections" | "rules";

export function LinkZone({
  tab,
  onTab,
  connections,
  connectionsError,
  snapshot,
  onFeedback,
  onRefresh,
  onOpenChecks,
  rulesReport,
  onSaveRules,
  rulesBusy,
}: {
  tab: LinkTab;
  onTab: (tab: LinkTab) => void;
  connections: ConnectionsDto | null;
  connectionsError: string;
  snapshot: SnapshotDto | null;
  onFeedback: (feedback: Feedback) => void;
  onRefresh: () => void;
  onOpenChecks: () => void;
  rulesReport: Feedback | null;
  onSaveRules: (rules: RuleDto[]) => Promise<boolean>;
  rulesBusy: boolean;
}) {
  const { t } = useI18n();

  return (
    <div className="mx-auto max-w-[980px]">
      <div className="mb-4 flex flex-wrap items-center gap-3">
        <div className="atlas-seg" role="tablist">
          <button
            type="button"
            role="tab"
            className={`atlas-seg-btn ${tab === "connections" ? "is-on" : ""}`}
            aria-selected={tab === "connections"}
            onClick={() => onTab("connections")}
          >
            {t("zone.diag.connections")}
          </button>
          <button
            type="button"
            role="tab"
            className={`atlas-seg-btn ${tab === "rules" ? "is-on" : ""}`}
            aria-selected={tab === "rules"}
            onClick={() => onTab("rules")}
          >
            {t("zone.core.rules")}
          </button>
        </div>
        <span className="text-[11px] text-faint">{t("zone.checklist.projection")}</span>
      </div>

      <div key={tab} className="atlas-view-enter">
        {tab === "connections" ? (
          <Connections
            data={connections}
            error={connectionsError}
            snapshot={snapshot}
            onFeedback={onFeedback}
            onRefresh={onRefresh}
            onOpenChecks={onOpenChecks}
          />
        ) : (
          <Rules report={rulesReport} onSave={onSaveRules} busy={rulesBusy} />
        )}
      </div>
    </div>
  );
}
