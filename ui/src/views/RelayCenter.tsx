import { useState } from "react";
import type { ConfigDto, ProbeId, SnapshotDto } from "../lib/ipc";
import * as ipc from "../lib/ipc";
import { auditTierText, formatStamp, sentinelUntested } from "../lib/derive";
import { useI18n } from "../lib/i18n";
import type { MessageKey } from "../lib/i18n";
import { Dot, GhostButton, SectionLabel, Tag } from "../components/Primitives";
import { ForceKillCard } from "../components/ForceKillCard";
import { TakeoverControl } from "../components/TakeoverControl";
import type { Feedback } from "../App";

/**
 * H2/I1 补位中心 — "点什么能治、治没治好".
 *
 * Every relay action is listed in one place with one of three states: ready (可执行), gated off with its
 * reason (门控关闭及原因), or registered as unimplemented (未实现登记). Evidence-before, re-check-after
 * and rollback text are read only from `status.json` audit; this view computes no verdict and never
 * auto-executes j4.8. j4.8's own card below is live since I1: the service offers, the card answers.
 */
export function RelayCenter({
  snapshot,
  config,
  onRetry,
  onFeedback,
  onTakeover,
  takeoverBusy,
}: {
  snapshot: SnapshotDto | null;
  config: ConfigDto | null;
  onRetry: () => void;
  onFeedback: (feedback: Feedback) => void;
  onTakeover: (intent: "takeover" | "release") => void;
  takeoverBusy: boolean;
}) {
  const { t } = useI18n();
  const status = snapshot?.status ?? null;
  const audit = status?.audit ?? null;
  const report = audit?.last ?? null;
  const probes = new Map<ProbeId, { verdict: string; evidence: string }>(
    (report?.probes ?? []).map((p) => [p.probe, { verdict: p.verdict, evidence: p.evidence }]),
  );
  const v6Tunnel = config?.ipv6 ?? false;
  const [armed, setArmed] = useState("");
  const [busy, setBusy] = useState("");

  const auditStandby = audit?.state === "leak-found" || audit?.state === "passed" || audit?.state === "checking";
  const patchable: string[] = report
    ? (() => {
        const out: string[] = [];
        if (probes.get("p2")?.verdict === "leak" && v6Tunnel) out.push("j4.1");
        if (probes.get("p6")?.verdict === "leak") out.push("j4.3");
        return out;
      })()
    : [];
  const v6Blocked = probes.get("p2")?.verdict === "leak" && !v6Tunnel;

  const items: {
    id: string;
    label: MessageKey;
    /** One plain sentence: what this entry actually does. Never an echo of the probe's `k=v` line. */
    plain: MessageKey;
    probe: ProbeId | null;
    state: "ready" | "gated" | "unimplemented";
    reason: string;
  }[] = [
    {
      id: "j4.1",
      label: "audit.patch.j4.1",
      plain: "zone.relay.plain.j41",
      probe: "p2",
      state: auditStandby && patchable.includes("j4.1") ? "ready" : "gated",
      reason: v6Blocked ? t("ck.standbyV6NoPatchTitle") : t("repair.gate.j41"),
    },
    {
      id: "j4.3",
      label: "audit.patch.j4.3",
      plain: "zone.relay.plain.j43",
      probe: "p6",
      state: auditStandby && patchable.includes("j4.3") ? "ready" : "gated",
      reason: t("repair.gate.j43"),
    },
    {
      id: "j4.6",
      label: "zone.relay.item.j4.6",
      plain: "zone.relay.plain.j41",
      probe: null,
      state: "unimplemented",
      reason: "",
    },
    {
      id: "j4.7",
      label: "zone.relay.item.j4.7",
      plain: "zone.relay.plain.j41",
      probe: null,
      state: "unimplemented",
      reason: "",
    },
  ];

  // 6.0.3: a shipped build does not list the entries that are registered but not implemented — they were
  // "占位卡" on the release review, and a card that can never act is just noise on a fix page.
  const listed = items.filter((item) => item.state !== "unimplemented");

  const run = async (item: string) => {
    setArmed("");
    setBusy(item);
    try {
      await ipc.requestPatch(item);
      onFeedback({ tone: "ok", text: `${item} · ${t("zone.relay.after")}` });
      window.setTimeout(onRetry, 6000);
    } catch (err) {
      onFeedback({ tone: "bad", text: ipc.errorText(err) });
    } finally {
      setBusy("");
    }
  };

  const rollbackLine = [status?.lastError, status?.service]
    .filter((line) => line && /rollback|回退|rolled/i.test(line))
    .join(" · ");

  return (
    <div className="mx-auto max-w-[920px]">
      <section className="card mb-5">
        <div className="flex flex-wrap items-baseline justify-between gap-2">
          <SectionLabel>{t("zone.relay.title")}</SectionLabel>
          <span className="text-[11px] text-faint">{t("zone.relay.subtitle")}</span>
        </div>
        <div className="px-2 pt-2 text-[11.5px] text-faint">
          {report ? (
            <>
              <Tag tone={report.tier === "passed" ? "ok" : "warn"}>{auditTierText(report, t)}</Tag>
              <span className="ml-2 tabular-nums">{formatStamp(report.finishedAt)}</span>
              {sentinelUntested(report) ? <span className="ml-2">{t("zone.checklist.sentinelNote")}</span> : null}
            </>
          ) : (
            t("audit.noResult")
          )}
        </div>
        {audit?.patchItem || audit?.patchNote ? (
          <div className="px-2 pt-1 text-[11.5px] text-faint">
            {audit.patchItem} {audit.patchNote}
          </div>
        ) : null}
        {rollbackLine ? (
          <div className="px-2 pt-1 text-[11.5px] text-warn">
            {t("zone.relay.rollback")}: {rollbackLine}
          </div>
        ) : null}
      </section>

      {/* K1: the same takeover control, driven by the same status.json block as StatusOverview. */}
      <div className="mb-4 flex justify-center">
        <TakeoverControl status={status} onTakeover={onTakeover} busy={takeoverBusy} />
      </div>

      {listed.map((item) => {
        const evidence = item.probe ? probes.get(item.probe) : null;
        return (
          <section key={item.id} className="card mb-4" data-relay={item.id} data-state={item.state}>
            <div className="flex flex-wrap items-center gap-2 px-2 text-[12.5px]">
              <Dot
                tone={item.state === "ready" ? "ok" : item.state === "gated" ? "warn" : "idle"}
                size={6}
              />
              <span className="text-ink">{t(item.label)}</span>
              <span className="ml-auto">
                <Tag
                  tone={
                    item.state === "ready" ? "ok" : item.state === "gated" ? "warn" : "neutral"
                  }
                >
                  {t(item.state === "ready" ? "zone.relay.ready" : "zone.relay.gated")}
                </Tag>
              </span>
            </div>
            {/* 6.0.3: one plain sentence per entry — what it does, in words a user would use. The j number,
                the probe verdict and the raw `k=v` readings all moved into the fold below. */}
            <div className="px-2 pt-1 text-[12px] leading-relaxed text-body">{t(item.plain)}</div>
            {item.reason ? (
              <div className="px-2 pt-1 text-[11.5px] leading-relaxed text-faint">{item.reason}</div>
            ) : null}
            {rollbackLine ? (
              <div className="px-2 pt-1 text-[11.5px] text-warn">{t("zone.relay.rolledBack")}</div>
            ) : null}
            {item.state === "ready" ? (
              <div className="mt-2 px-2">
                <GhostButton
                  onClick={() => (armed === item.id ? void run(item.id) : setArmed(item.id))}
                  disabled={busy !== ""}
                  title={t("zone.relay.armed")}
                >
                  {busy === item.id
                    ? t("zone.relay.running")
                    : armed === item.id
                      ? t("ck.standbyPatchConfirm")
                      : t("zone.relay.run")}
                </GhostButton>
              </div>
            ) : null}
            <details className="px-2 pb-1 pt-1.5" data-zone="relay-detail-fold">
              <summary className="cursor-pointer select-none text-[11.5px] text-faint">
                {t("zone.relay.techFold")}
              </summary>
              <div className="mt-1 space-y-0.5 text-[11px] leading-relaxed text-faint">
                <div className="break-words">
                  {`${item.id} · ${t("zone.relay.before")}: `}
                  {evidence
                    ? `${item.probe} ${evidence.verdict} · ${evidence.evidence}`
                    : t("zone.relay.noEvidence")}
                </div>
                <div className="break-words">
                  {`${t("zone.relay.after")}: `}
                  {report?.finishedAt ? `${formatStamp(report.finishedAt)} · ${auditTierText(report, t)}` : "—"}
                </div>
                <div className="break-words">{`${t("zone.relay.rollback")}: ${rollbackLine || "—"}`}</div>
              </div>
            </details>
          </section>
        );
      })}

      {/* I1：2.3.2 j4.8 强杀申请卡真接线 —— 服务层 offer/门控/执行链原样，窗口只呈现五要素与作答。 */}
      <ForceKillCard kill={audit?.kill} onRetry={onRetry} />
    </div>
  );
}
