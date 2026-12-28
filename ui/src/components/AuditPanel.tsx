import { useState } from "react";
import { errorText, requestPatch } from "../lib/ipc";
import type { AuditReport, AuditStatus, ProbeId, ProbeResult } from "../lib/ipc";
import {
  auditRows,
  auditTierText,
  formatMillis,
  formatStamp,
  knownLeakOf,
  sentinelUntested,
  verdictTone,
  webrtcLeakSentence,
} from "../lib/derive";
import { useI18n } from "../lib/i18n";
import type { MessageKey } from "../lib/i18n";
import { Dot, GhostButton, SectionLabel, Spinner, Tag } from "./Primitives";

/**
 * The upstream check, as the service sees it (2.3.0).
 *
 * Every number here comes from `status.audit`; this file decides nothing. The table always shows all seven
 * probes — a probe that came back `untested` keeps its row and says so, because "we could not measure this"
 * is a finding, not a blank.
 */
export function AuditPanel({
  audit,
  onRun,
  running,
}: {
  audit: AuditStatus | null;
  onRun: () => void;
  /** A `request_audit` is in flight: the button says so rather than accepting a second click. */
  running: boolean;
}) {
  const { t } = useI18n();
  const [confirmItem, setConfirmItem] = useState("");
  const [patching, setPatching] = useState(false);
  const [note, setNote] = useState("");

  if (!audit) {
    return (
      <section className="card mb-5">
        <SectionLabel>{t("audit.title")}</SectionLabel>
        <div className="px-2 py-2 text-[12px] leading-relaxed text-muted">{t("audit.off")}</div>
      </section>
    );
  }

  const report: AuditReport | null = audit.last;
  const rows = auditRows(report);
  const probes = new Map<ProbeId, ProbeResult>((report?.probes ?? []).map((probe) => [probe.probe, probe]));
  const p5 = probes.get("p5");
  const leaks = new Set((report?.probes ?? []).filter((probe) => probe.verdict === "leak").map((probe) => probe.probe));
  // J4 order, and only the items this build can actually carry out. j4.2 (DNS takeover) and j4.4 (fake-IP
  // switch) are proposals: the button is there so the operator sees the plan, disabled and labelled as such.
  const proposals: { item: string; label: string; ready: boolean }[] = [];
  if (leaks.has("p2")) proposals.push({ item: "j4.1", label: t("audit.patch.j4.1"), ready: true });
  if (leaks.has("p3")) proposals.push({ item: "j4.2", label: "j4.2", ready: false });
  if (leaks.has("p6")) proposals.push({ item: "j4.3", label: t("audit.patch.j4.3"), ready: true });
  if (leaks.has("p7")) proposals.push({ item: "j4.4", label: "j4.4", ready: false });

  const checking = audit.state === "checking";
  const failedOnly = (report?.probes ?? []).filter((probe) => probe.verdict !== "pass");

  const apply = async (item: string) => {
    setPatching(true);
    try {
      await requestPatch(item);
      setNote(t("audit.patch.done", { note: item }));
      setConfirmItem("");
    } catch (error) {
      setNote(errorText(error));
    } finally {
      setPatching(false);
    }
  };

  return (
    <section className="card mb-5">
      <div className="flex flex-wrap items-baseline justify-between gap-2">
        <SectionLabel>{t("audit.title")}</SectionLabel>
        <div className="flex items-center gap-2">
          {checking ? <Spinner size={11} /> : null}
          <GhostButton onClick={onRun} disabled={running || checking} title={t("audit.hint")}>
            {running || checking ? t("audit.checking") : t("audit.checkNow")}
          </GhostButton>
        </div>
      </div>

      <div className="mb-2 px-2 text-[12px] leading-relaxed text-muted">{t("audit.hint")}</div>

      {checking ? (
        <div className="px-2 pb-2 text-[12px] tabular-nums text-muted">
          {audit.phase === "waiting-upstream"
            ? t("audit.waiting", { n: audit.waitingSeconds, max: 120 })
            : audit.message || t("audit.checking")}
        </div>
      ) : null}

      {report ? (
        <div className="mb-1 flex flex-wrap items-center gap-2 px-2 text-[11.5px] tabular-nums text-faint">
          <Tag tone={report.tier === "passed" ? "ok" : report.tier === "leak-found" || report.tier === "upstream-down" ? "bad" : "warn"}>
            {auditTierText(report, t)}
          </Tag>
          <span>{t(`audit.trigger.${report.trigger}` as MessageKey)}</span>
          <span>·</span>
          <span>{t("audit.finished", { when: formatStamp(report.finishedAt) })}</span>
          {audit.expired ? <Tag tone="warn">{t("audit.expired")}</Tag> : null}
        </div>
      ) : (
        <div className="px-2 pb-1 text-[12px] text-faint">{t("audit.noResult")}</div>
      )}

      <div className="mt-1">
        {rows.map((row) => {
          const probe: ProbeResult | undefined = probes.get(row.id as ProbeId);
          const known = probe && probe.verdict === "leak" ? knownLeakOf(audit, probe) : null;
          return (
            <div key={row.id} className="reveal flex items-center gap-3 px-2 py-1.5 text-[12.5px]">
              <Dot tone={row.verdict ? verdictTone(row.verdict) : "idle"} size={6} />
              <span className="w-[132px] shrink-0 text-ink">{t(`audit.probe.${row.id}` as MessageKey)}</span>
              <span className="truncate text-muted" title={row.evidence}>
                {row.evidence || "—"}
              </span>
              {/* T3.2: a repeat of yesterday's reading is labelled with its first sighting; a reading the book
                  has never seen keeps the "new" tag, so the two cannot be mistaken for each other. */}
              {probe?.verdict === "leak" ? (
                known ? (
                  <Tag tone="warn" title={row.evidence}>
                    {t("audit.knownLeak", { when: formatStamp(known.firstSeen) })}
                  </Tag>
                ) : (
                  <Tag tone="bad">{t("audit.newLeak")}</Tag>
                )
              ) : null}
              <span className="ml-auto shrink-0 tabular-nums text-[11px] text-faint">
                {row.verdict ? t(`audit.verdict.${row.verdict}` as MessageKey) : "—"}
                {row.millis ? ` · ${formatMillis(row.millis)}` : ""}
                {row.path !== "none" ? ` · ${t(`audit.path.${row.path}` as MessageKey)}` : ""}
              </span>
            </div>
          );
        })}
      </div>

      {/* R1: the sentinel's `untested` is the expected reading, and the table says so instead of hiding the row
          or dressing it up as a pass. */}
      {sentinelUntested(report) ? (
        <div className="px-2 pb-1 text-[11px] leading-snug text-faint">{t("audit.sentinelNote")}</div>
      ) : null}

      {/* T3.4: `exit-mismatch` is a term; this is the consequence, in the window's own language. */}
      {p5?.verdict === "leak" ? (
        <div className="px-2 pb-1 text-[11px] leading-snug text-bad">{webrtcLeakSentence(p5.evidence, t)}</div>
      ) : null}

      {report && report.exitIp ? (
        <div className="px-2 pt-2 text-[11.5px] tabular-nums text-muted">
          {report.exitIp}
          {report.exitCountry ? ` · ${report.exitCountry}` : ""}
          {report.exitSources ? <span className="text-faint"> — {report.exitSources}</span> : null}
        </div>
      ) : null}

      {failedOnly.length > 0 && proposals.length > 0 ? (
        <div className="mt-2 border-t border-[var(--stroke)] pt-2">
          {proposals.map((proposal) => (
            <div key={proposal.item} className="flex items-center gap-2 px-2 py-1">
              <Dot tone={proposal.ready ? "warn" : "idle"} size={6} />
              <span className="text-[12px] text-ink">{proposal.label}</span>
              <GhostButton
                onClick={() => setConfirmItem(proposal.item)}
                disabled={!proposal.ready || patching || confirmItem === proposal.item}
                title={proposal.ready ? t("audit.patch.askBody") : t("audit.patch.pending")}
                className="ml-auto whitespace-nowrap"
              >
                {proposal.ready ? t("audit.patch.confirm") : t("audit.patch.pending")}
              </GhostButton>
            </div>
          ))}
        </div>
      ) : null}

      {confirmItem ? (
        <div className="fixed inset-0 z-20 flex items-center justify-center bg-black/25 p-6" onClick={() => setConfirmItem("")}>
          <div className="card w-full max-w-[420px]" onClick={(event) => event.stopPropagation()}>
            <div className="text-[13px] font-medium text-ink">
              {t("audit.patch.askTitle", {
                item: proposals.find((proposal) => proposal.item === confirmItem)?.label ?? confirmItem,
              })}
            </div>
            <div className="mt-1 text-[12px] leading-relaxed text-muted">{t("audit.patch.askBody")}</div>
            <div className="mt-3 flex justify-end gap-2">
              <GhostButton onClick={() => setConfirmItem("")} disabled={patching}>
                {t("audit.patch.cancel")}
              </GhostButton>
              <GhostButton onClick={() => void apply(confirmItem)} disabled={patching}>
                {patching ? t("audit.checking") : t("audit.patch.confirm")}
              </GhostButton>
            </div>
          </div>
        </div>
      ) : null}

      {audit.patchNote || note ? (
        <div className="mt-1 px-2 text-[11.5px] leading-snug text-muted">{note || t("audit.patch.done", { note: audit.patchNote })}</div>
      ) : null}
    </section>
  );
}
