import { useState } from "react";
import type { CheckDto, ConfigDto, DiagDto, SnapshotDto } from "../lib/ipc";
import { useI18n } from "../lib/i18n";
import type { Feedback } from "../App";
import type { RepairAction } from "../lib/repair";
import { Checklist } from "./Checklist";
import { Checks } from "./Checks";
import { RelayCenter } from "./RelayCenter";

/**
 * v6.0 检查与修复 — 检查表 / 本机体检 / 补位中心, one glass segmented control apart.
 *
 * The three were already neighbours in 5.x; what changes is that they are now *the zone* instead of three
 * sub-tabs reached through a diagnostics corridor. Each renders its original component unchanged, so
 * `derive.test.ts` keeps its L1–L5 and I1 assertions on exactly the same source text.
 *
 * `j4.2 / j4.4 / j4.6 / j4.7` — registered, never implemented — are parked in a folded footer panel so a
 * daily look at this zone is about real leaks, not about four rows that cannot act.
 */
export type RepairTab = "checklist" | "checks" | "relay";

export function RepairZone({
  tab,
  onTab,
  snapshot,
  config,
  checks,
  checksError,
  onRepairAction,
  onRecheck,
  onRetry,
  busy,
  onOpenDiagnostics,
  onFeedback,
  onTakeover,
  takeoverBusy,
  onExport,
  exporting,
  diag,
  diagError,
  onOpenRoot,
  onOpenSettings,
  onRetryRecovery,
  recovering,
  recoveryNote,
}: {
  tab: RepairTab;
  onTab: (tab: RepairTab) => void;
  snapshot: SnapshotDto | null;
  config: ConfigDto | null;
  checks: CheckDto[];
  checksError: string;
  onRepairAction: (action: RepairAction) => void;
  onRecheck: () => void;
  /** Bumps the poller epoch so the repair center re-reads status.json on demand. */
  onRetry: () => void;
  busy: boolean;
  onOpenDiagnostics: () => void;
  onFeedback: (feedback: Feedback) => void;
  onTakeover: (intent: "takeover" | "release") => void;
  takeoverBusy: boolean;
  onExport: () => void;
  exporting: boolean;
  diag: DiagDto | null;
  diagError: string;
  onOpenRoot: () => void;
  onOpenSettings: () => void;
  onRetryRecovery: () => void;
  recovering: boolean;
  recoveryNote: string;
}) {
  const { t } = useI18n();
  const [advanced, setAdvanced] = useState(false);

  return (
    <div className="mx-auto max-w-[980px]">
      <div className="mb-4 flex flex-wrap items-center gap-3">
        <div className="atlas-seg" role="tablist">
          {(
            [
              { id: "checklist", label: "zone.nav.checklist" },
              { id: "checks", label: "zone.diag.checks" },
              { id: "relay", label: "zone.nav.relay" },
            ] as { id: RepairTab; label: "zone.nav.checklist" | "zone.diag.checks" | "zone.nav.relay" }[]
          ).map((item) => (
            <button
              key={item.id}
              type="button"
              role="tab"
              aria-selected={tab === item.id}
              className={`atlas-seg-btn ${tab === item.id ? "is-on" : ""}`}
              onClick={() => onTab(item.id)}
            >
              {t(item.label)}
            </button>
          ))}
        </div>
        <span className="text-[11px] text-faint">{t("zone.checklist.projection")}</span>
      </div>

      <div key={tab} className="atlas-view-enter">
        {tab === "checklist" ? (
          <Checklist
            snapshot={snapshot}
            config={config}
            onOpenDiagnostics={onOpenDiagnostics}
            onRepairAction={onRepairAction}
            onRecheck={onRecheck}
            busy={busy}
          />
        ) : null}
        {tab === "checks" ? (
          <Checks
            checks={checks}
            checksError={checksError}
            snapshot={snapshot}
            config={config}
            onExport={onExport}
            exporting={exporting}
            diag={diag}
            diagError={diagError}
            onOpenRoot={onOpenRoot}
            onOpenSettings={onOpenSettings}
            onRetryRecovery={onRetryRecovery}
            recovering={recovering}
            recoveryNote={recoveryNote}
            // 与 5.x 一致：体检段不再重复一张审计表（检查表是唯一真相），也顺带让 j4.2/j4.4 两个
            // 只出按钮不出动作的占位行不进入日常视野——它们在底部「高级 · 未实现登记」里如实登记。
            diagnostics
            onOpenChecklist={() => onTab("checklist")}
          />
        ) : null}
        {tab === "relay" ? (
          <RelayCenter
            snapshot={snapshot}
            config={config}
            onRetry={onRetry}
            onFeedback={onFeedback}
            onTakeover={onTakeover}
            takeoverBusy={takeoverBusy}
          />
        ) : null}
      </div>

      {/* ------------------------------------------------ advanced / registered only */}
      <section className="atlas-glass mt-5 px-5 py-3">
        <button
          type="button"
          className="flex w-full items-center gap-2 text-left text-[11.5px] text-faint"
          aria-expanded={advanced}
          onClick={() => setAdvanced((value) => !value)}
        >
          <span
            className="inline-block transition-transform duration-200"
            style={{ transform: advanced ? "rotate(90deg)" : "none" }}
          >
            ▸
          </span>
          <span>{t("zone.repair.adv.title")}</span>
        </button>
        {advanced ? (
          <div className="mt-2 space-y-1.5 border-t border-[rgba(15,23,42,0.08)] pt-2 text-[11.5px] leading-relaxed text-faint">
            <div>{t("zone.repair.adv.note")}</div>
            <div>· {t("zone.repair.adv.j42")}</div>
            <div>· {t("zone.repair.adv.j44")}</div>
            <div>· {t("zone.repair.adv.j46")}</div>
            <div>· {t("zone.repair.adv.j47")}</div>
            <div className="pt-1">
              <button type="button" className="underline" onClick={() => onTab("relay")}>
                {t("zone.nav.relay")}
              </button>
            </div>
          </div>
        ) : null}
      </section>
    </div>
  );
}
