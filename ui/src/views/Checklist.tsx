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
import { Dot, SectionLabel, Tag } from "../components/Primitives";
import { RepairCard } from "../components/RepairCard";

/**
 * 检查与修复 · 检查表. Answers only "漏在哪".
 *
 * Read-only projection of the audit block: seven rows in fixed order (question / answer / what it read),
 * every `untested` and every `leak` kept in place, p3 labelled as a sentinel, known-leak first-seen on the
 * same row. No verdict is computed here and no row is ever folded away. The machine's `k=v;k=v` readings
 * stay in the row's title; the visible line is the plain next step, so nobody has to read probe ids.
 */
export function Checklist({
  snapshot,
  config,
  onRepairAction,
  onRecheck,
  busy,
}: {
  snapshot: SnapshotDto | null;
  config: ConfigDto | null;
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
    <div className="w-full">
      <section className="atlas-glass mb-4 px-5 py-4">
        <div className="flex flex-wrap items-baseline justify-between gap-2">
          <SectionLabel>{t("zone.checklist.title")}</SectionLabel>
          <span className="text-[11px] text-faint">
            {report?.finishedAt ? `${t("zone.checklist.finished")} ${formatStamp(report.finishedAt)}` : ""}
          </span>
        </div>
        <div className="text-[12px] leading-relaxed text-muted">{t("zone.checklist.subtitle")}</div>

        {report ? (
          <div className="mt-2 flex flex-wrap items-center gap-2 text-[11.5px] tabular-nums text-faint">
            <Tag tone={report.tier === "passed" ? "ok" : report.tier === "leak-found" || report.tier === "upstream-down" ? "bad" : "warn"}>
              {auditTierText(report, t)}
            </Tag>
            <span>{t(`audit.trigger.${report.trigger}` as MessageKey)}</span>
            {audit?.expired ? <Tag tone="warn">{t("zone.expired")}</Tag> : null}
          </div>
        ) : (
          <div className="mt-2 text-[12px] text-faint">{t("audit.noResult")}</div>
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

        <div className="mt-3 space-y-2.5">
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
                className="rounded-[14px] border border-line bg-[var(--row-hover)] px-3.5 py-[13px] text-[12.5px]"
              >
                <div className="flex flex-wrap items-center gap-x-3 gap-y-1.5">
                  <span className="flex min-w-0 flex-1 items-start gap-2.5">
                    <span className="mt-[5px]">
                      <Dot tone={row.verdict ? verdictTone(row.verdict) : "idle"} size={7} />
                    </span>
                    <div className="min-w-0">
                      <div className="flex flex-wrap items-center gap-2 text-[13px] font-semibold text-ink">
                        <span>{t(`audit.probe.${row.id}` as MessageKey)}</span>
                        {row.sentinel ? <Tag tone="info">{t("zone.checklist.sentinel")}</Tag> : null}
                      </div>
                      {/* The plain reading stands in for the raw `k=v` evidence; the machine text stays in the tooltip. */}
                      <div className="mt-0.5 truncate text-[12px] text-muted" title={row.evidence}>
                        {nextStep || row.evidence || "—"}
                      </div>
                    </div>
                  </span>
                  <span className="flex flex-wrap items-center gap-2">
                    {row.verdict ? (
                      <Tag tone={row.verdict === "leak" ? "bad" : row.verdict === "untested" ? "warn" : "ok"}>
                        {t(`audit.verdict.${row.verdict}` as MessageKey)}
                      </Tag>
                    ) : null}
                    {probe?.verdict === "leak" ? (
                      known ? (
                        <Tag tone="warn" title={row.evidence}>
                          {t("zone.checklist.firstSeen")} {formatStamp(known.firstSeen)}
                        </Tag>
                      ) : (
                        <Tag tone="bad">{t("audit.newLeak")}</Tag>
                      )
                    ) : null}
                    <span className="tabular-nums text-[11px] text-faint">
                      {formatMillis(row.millis)}
                      {row.path !== "none" ? ` · ${t(`audit.path.${row.path}` as MessageKey)}` : ""}
                    </span>
                  </span>
                </div>
                {probe?.verdict === "leak" ? (
                  <RepairCard
                    probe={row.id}
                    status={status}
                    config={config}
                    known={Boolean(known)}
                    reason={probe.reason}
                    onAction={onRepairAction}
                    onRecheck={onRecheck}
                    busy={busy}
                  />
                ) : null}
              </div>
            );
          })}
        </div>

        {sentinelUntested(report) ? (
          <div className="pt-2 text-[11px] leading-snug text-faint">{t("zone.checklist.sentinelNote")}</div>
        ) : null}
      </section>
    </div>
  );
}
