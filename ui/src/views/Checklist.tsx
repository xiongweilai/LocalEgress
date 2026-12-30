import type { ConfigDto, ProbeId, ProbeResult, SnapshotDto } from "../lib/ipc";
import type { RepairAction } from "../lib/repair";
import {
  auditRows,
  auditTierText,
  formatMillis,
  formatStamp,
  knownLeakOf,
  probeNextStep,
  sentinelUntested,
  verdictTone,
} from "../lib/derive";
import { useI18n } from "../lib/i18n";
import type { MessageKey } from "../lib/i18n";
import { Dot, GhostButton, SectionLabel, Tag } from "../components/Primitives";
import { RepairCard } from "../components/RepairCard";

/**
 * G5 step one — 检查表. Answers only "漏在哪".
 *
 * Read-only projection of `status.json` audit block: seven rows in fixed order (name / result /
 * evidence / elapsed), every `untested` and every `leak` kept in place, p3 labelled as a sentinel,
 * known-leak first-seen on the same row. No verdict is computed here and no row is ever folded away.
 * The old check area is a diagnostics subpage and does not compete with this table for the truth.
 */
export function Checklist({
  snapshot,
  config,
  onOpenDiagnostics,
  onRepairAction,
  onRecheck,
  busy,
}: {
  snapshot: SnapshotDto | null;
  config: ConfigDto | null;
  onOpenDiagnostics: () => void;
  onRepairAction: (action: RepairAction) => void;
  onRecheck: () => void;
  busy: boolean;
}) {
  const { t } = useI18n();
  const status = snapshot?.status ?? null;
  const audit = status?.audit ?? null;
  const report = audit?.last ?? null;
  const rows = auditRows(report);
  const probes = new Map<ProbeId, ProbeResult>((report?.probes ?? []).map((probe) => [probe.probe, probe]));

  return (
    <div className="mx-auto max-w-[920px]">
      <section className="card mb-5">
        <div className="flex flex-wrap items-baseline justify-between gap-2">
          <SectionLabel>{t("zone.checklist.title")}</SectionLabel>
          <span className="text-[11px] text-faint">{t("zone.checklist.projection")}</span>
        </div>
        <div className="px-2 pb-2 text-[12px] leading-relaxed text-muted">{t("zone.checklist.subtitle")}</div>

        {report ? (
          <div className="mb-2 flex flex-wrap items-center gap-2 px-2 text-[11.5px] tabular-nums text-faint">
            <Tag tone={report.tier === "passed" ? "ok" : report.tier === "leak-found" || report.tier === "upstream-down" ? "bad" : "warn"}>
              {auditTierText(report, t)}
            </Tag>
            <span>{t(`audit.trigger.${report.trigger}` as MessageKey)}</span>
            <span>·</span>
            <span>{t("zone.checklist.finished")} {formatStamp(report.finishedAt)}</span>
            {audit?.expired ? <Tag tone="warn">{t("zone.expired")}</Tag> : null}
          </div>
        ) : (
          <div className="px-2 pb-1 text-[12px] text-faint">{t("audit.noResult")}</div>
        )}

        {audit?.kill?.state === "offered" ? (
          <RepairCard
            probe="foreign"
            status={status}
            config={config}
            known={false}
            onAction={onRepairAction}
            onRecheck={onRecheck}
            busy={busy}
          />
        ) : null}
        {report?.tier === "upstream-down" ? (
          <RepairCard
            probe="upstream"
            status={status}
            config={config}
            known={false}
            onAction={onRepairAction}
            onRecheck={onRecheck}
            busy={busy}
          />
        ) : null}

        <div className="border-t border-[var(--stroke)] pt-1">
          {rows.map((row) => {
            const probe = probes.get(row.id);
            const known = probe && probe.verdict === "leak" ? knownLeakOf(audit, probe) : null;
            // v5.1: an `untested` or `foreign-fake-ip` row says what to do next; a plain leak keeps its
            // repair card as the handbook, so no second sentence competes with it.
            const nextStep = probeNextStep(row.id, row.verdict, row.evidence, t);
            return (
              <div
                key={row.id}
                data-probe={row.id}
                data-verdict={row.verdict ?? "none"}
                className="reveal flex flex-wrap items-center gap-x-3 gap-y-1 border-b border-[var(--stroke)]/60 px-2 py-2 text-[12.5px] last:border-b-0"
              >
                <Dot tone={row.verdict ? verdictTone(row.verdict) : "idle"} size={6} />
                <span className="w-[150px] shrink-0 text-ink">{t(`audit.probe.${row.id}` as MessageKey)}</span>
                {row.sentinel ? <Tag tone="info">{t("zone.checklist.sentinel")}</Tag> : null}
                <span className="w-[52px] shrink-0 text-[11.5px] text-muted">
                  {row.verdict ? t(`audit.verdict.${row.verdict}` as MessageKey) : "—"}
                </span>
                <span className="min-w-[220px] flex-1 truncate text-muted" title={row.evidence}>
                  {row.evidence || "—"}
                </span>
                {probe?.verdict === "leak" ? (
                  known ? (
                    <Tag tone="warn" title={row.evidence}>
                      {t("zone.checklist.firstSeen")} {formatStamp(known.firstSeen)}
                    </Tag>
                  ) : (
                    <Tag tone="bad">{t("audit.newLeak")}</Tag>
                  )
                ) : null}
                <span className="ml-auto shrink-0 tabular-nums text-[11px] text-faint">
                  {formatMillis(row.millis)}
                  {row.path !== "none" ? ` · ${t(`audit.path.${row.path}` as MessageKey)}` : ""}
                </span>
                {probe?.verdict === "leak" ? (
                  <RepairCard
                    probe={row.id}
                    status={status}
                    config={config}
                    known={Boolean(known)}
                    onAction={onRepairAction}
                    onRecheck={onRecheck}
                    busy={busy}
                  />
                ) : null}
                {nextStep ? (
                  <div className="w-full pl-[162px] text-[11px] leading-snug text-faint">{nextStep}</div>
                ) : null}
              </div>
            );
          })}
        </div>

        {sentinelUntested(report) ? (
          <div className="px-2 pt-2 text-[11px] leading-snug text-faint">{t("zone.checklist.sentinelNote")}</div>
        ) : null}
      </section>

      <section className="card">
        <div className="flex items-center gap-2 px-2 py-2">
          <span className="text-[11.5px] text-faint">{t("zone.diagnostics")}</span>
          <GhostButton onClick={onOpenDiagnostics}>{t("zone.openDiagnostics")}</GhostButton>
        </div>
      </section>
    </div>
  );
}
