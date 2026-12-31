import { useState } from "react";
import type { KillCandidateDto, KillOfferDto } from "../lib/ipc";
import * as ipc from "../lib/ipc";
import { useI18n } from "../lib/i18n";
import type { MessageKey } from "../lib/i18n";
import { killResultKey, killSkipKey } from "../lib/derive";
import { Dot, GhostButton } from "./Primitives";

/**
 * I1 补位中心 — 强杀申请卡真接线（2.3.2 j4.8 语义零改动）。
 *
 * The five elements (identity, trigger, what it can/cannot fix, consequence, quota), the silent-refusal
 * wording, the "Ask again" entry and the result / re-check / rollback lines are the 2.3.2 card's verbatim
 * wording. What changed in 3.1 is only the wiring: the buttons now answer the service's offer through the
 * existing `request_kill` → `data/kill-request.json` → `take_kill_request` one-shot channel. No verdict is
 * computed here, j4.8 is never auto-executed, and `approved` is armed on the first click and sent on the second.
 */

/** j4.8 evidence words: the card says *why* a device was classified, and the inventory is readable even when
 * the gate offered nothing at all ("where is the strong kill?"). */
const KILL_EVIDENCE_KEY: Array<[string, MessageKey]> = [
  ["name-not-ours", "ck.killEv.nameNotOurs"],
  ["foreign-holder", "ck.killEv.foreignHolder"],
  ["route-holds-default", "ck.killEv.routeHoldsDefault"],
  ["desc-other-product", "ck.killEv.descOtherProduct"],
  ["own-core-running", "ck.killEv.ownCoreRunning"],
  ["stale-node", "ck.killEv.staleNode"],
];

export function killEvidenceText(evidence: string, t: (key: MessageKey) => string): string {
  const words = evidence
    .split(",")
    .map((token) => token.trim())
    .filter((token) => token.length > 0)
    .map((token) => {
      const found = KILL_EVIDENCE_KEY.find(([literal]) => literal === token);
      return found ? t(found[1]) : token;
    });
  return words.length > 0 ? words.join(" + ") : t("ck.killEv.none");
}

export function ForceKillCard({
  kill,
  onRetry,
}: {
  kill: KillOfferDto | null | undefined;
  /** Read the snapshot again shortly after a decision, so the next service state shows up at once. */
  onRetry?: () => void;
}) {
  const { t } = useI18n();
  const [armedKill, setArmedKill] = useState(false);
  const [killBusy, setKillBusy] = useState(false);
  const [killError, setKillError] = useState("");

  // The offer is the service's; the window only answers it, and "approved" is armed once before it is sent —
  // the same two-click rule the patch entry follows.
  const answerKill = async (decision: "approved" | "rejected" | "restore" | "reoffer") => {
    if (!kill) return;
    setKillBusy(true);
    setKillError("");
    setArmedKill(false);
    try {
      await ipc.requestKill(decision, kill.device, kill.deviceName);
      // The service consumes the request on its next poll; re-read after that so the card shows the new state.
      window.setTimeout(() => onRetry?.(), 2500);
    } catch (error) {
      setKillError(ipc.errorText(error));
    } finally {
      setKillBusy(false);
    }
  };

  const showCard =
    !!kill &&
    (kill.state === "offered" ||
      kill.state === "executing" ||
      !!kill.result ||
      kill.restore ||
      kill.skipReason === "silenced" ||
      (kill.candidates?.length ?? 0) > 0);

  if (!showCard || !kill) {
    return (
      <section className="card mb-5" data-zone="relay-kill-card">
        <div className="flex flex-wrap items-center gap-2 px-2 text-[12.5px]">
          <Dot tone="idle" size={6} />
          <span className="text-ink">{t("ck.killTitle")}</span>
          <span className="ml-auto text-[11px] tabular-nums text-faint">{kill?.since || "—"}</span>
        </div>
        <div className="px-2 pt-1 text-[11px] leading-relaxed text-faint">{t("zone.relay.killNoRound")}</div>
      </section>
    );
  }

  return (
    <section className="card mb-5" data-zone="relay-kill-card" data-kill-state={kill.state || "none"}>
      <div className="flex flex-wrap items-center gap-2 px-2 text-[12.5px]">
        <Dot tone={kill.result === "ok" ? "ok" : "warn"} size={6} />
        <span className="text-ink">{t("ck.killTitle")}</span>
        <span className="ml-auto text-[11px] tabular-nums text-faint">{kill.since}</span>
      </div>

      {kill.candidates?.length > 0 ? (
        <div className="mt-1 px-2 text-[12px] leading-relaxed text-muted">
          {kill.candidates.map((candidate: KillCandidateDto) => (
            <div key={candidate.instanceId}>
              <span className="text-ink">{candidate.friendlyName}</span>
              {!candidate.carriesDefault && candidate.class === "foreign" ? (
                <span className="text-faint">{" · "}{t("ck.killDeviceOffPath")}</span>
              ) : null}
            </div>
          ))}
        </div>
      ) : null}

      {kill.state === "offered" ? (
        <>
          {/* 6.0.2: the card reads as two plain lines — who holds the tunnel, and what clicking costs — and
              everything an operator does not need at a glance (GUID, `name-not-ours,…` evidence codes, quota,
              the IPv6 sentence) lives in the collapsed block below. */}
          <div className="mt-1 px-2 text-[12px] leading-relaxed text-muted">
            <div className="text-ink">{t(killConsequenceKey(kill))}</div>
          </div>
          <div className="mt-2 flex flex-wrap items-center gap-1 px-2">
            <GhostButton
              onClick={() => (armedKill ? void answerKill("approved") : setArmedKill(true))}
              disabled={killBusy}
              title={t("ck.killApproveTitle")}
              className="whitespace-nowrap"
            >
              {killBusy ? t("ck.killRunning") : armedKill ? t("ck.standbyPatchConfirm") : t("ck.killApprove")}
            </GhostButton>
            <GhostButton
              onClick={() => {
                setArmedKill(false);
                void answerKill("rejected");
              }}
              disabled={killBusy}
              title={t("ck.killRejectTitle")}
              className="whitespace-nowrap"
            >
              {t("ck.killReject")}
            </GhostButton>
          </div>

          <details className="mt-2 px-2" data-zone="kill-detail-fold">
            <summary className="cursor-pointer select-none text-[11.5px] text-faint">{t("ck.killDetailFold")}</summary>
            {/* K3.2 five elements, kept verbatim — instruction, not deletion. */}
            <div className="mt-1 text-[12px] leading-relaxed text-muted">
              <div>
                {t("ck.killIdentity")
                  .replace("{name}", kill.deviceName)
                  .replace("{instance}", shortInstance(kill.device))}
              </div>
              <div className="text-faint">{t("ck.killEvidence").replace("{evidence}", kill.evidence || "—")}</div>
              <div className="text-faint">
                {t("ck.killTrigger")
                  .replace("{trigger}", kill.trigger)
                  .replace("{evidence}", kill.triggerEvidence || "—")}
              </div>
              {/* 6.0.2: the IPv6 sentence is only true of a p2 leak. On a p7 (foreign fake-IP pool) kill it was
                  a contradiction, so it is said only when p2 is in this round's trigger set. */}
              {triggerHasP2(kill.trigger) ? (
                <div className="text-ink">{kill.carryV6 ? t("ck.killCanFix") : t("ck.killCannotFix")}</div>
              ) : null}
              <div className="text-faint">{t("ck.killConsequence")}</div>
              <div className="text-faint">
                {t("ck.killQuota")
                  .replace("{used}", String(kill.appliedThisHour))
                  .replace("{limit}", String(kill.limitThisHour))}
              </div>
            </div>
          </details>
        </>
      ) : null}

      {kill.state === "executing" ? (
        <div className="px-2 pt-1 text-[12px] text-muted">{t("ck.killRunning")}</div>
      ) : null}

      {kill.state !== "offered" && kill.state !== "executing" ? (
        <div className="mt-1 px-2 text-[12px] leading-relaxed text-muted">
          {kill.result ? (
            <div className="text-ink">{t(killResultKey(kill.result)).replace("{note}", kill.resultNote || "—")}</div>
          ) : null}
          {kill.recheck ? (
            <div className="text-faint">
              {t("ck.killRecheck")}: <span className="tabular-nums">{kill.recheck}</span>
            </div>
          ) : null}
          {!kill.result && kill.skipReason ? (
            <div className="text-faint">{t(killSkipKey(kill.skipReason))}</div>
          ) : null}
          {/* 6.0.1: the inventory can be published while no offer is open (a leak the gate does not act on).
              Say so, so a listed device never reads as a button that is missing its action. */}
          {!kill.result && !kill.skipReason && (kill.candidates?.length ?? 0) > 0 ? (
            <div className="text-faint">{t("ck.killNoOfferHint")}</div>
          ) : null}
          {/* A refusal is session-only, so the manual entry must exist — otherwise the operator has no way
              back short of restarting the service. It clears this leak's refusals and lets the same gate decide. */}
          {!kill.result && kill.skipReason === "silenced" ? (
            <div className="mt-1">
              <GhostButton
                onClick={() => void answerKill("reoffer")}
                disabled={killBusy}
                title={t("ck.killReofferTitle")}
                className="whitespace-nowrap"
              >
                {t("ck.killReoffer")}
              </GhostButton>
            </div>
          ) : null}
        </div>
      ) : null}

      {kill.restore ? (
        <div className="mt-2 px-2">
          <GhostButton
            onClick={() => void answerKill("restore")}
            disabled={killBusy}
            title={t("ck.killRestoreTitle")}
            className="whitespace-nowrap"
          >
            {t("ck.killRestore")}
          </GhostButton>
        </div>
      ) : null}

      {killError ? <div className="mt-1 px-2 text-[11.5px] text-warn">{killError}</div> : null}
    </section>
  );
}

export function shortInstance(instanceId: string): string {
  const tail = instanceId.split("\\").pop() ?? instanceId;
  return tail.length > 12 ? `…${tail.slice(-12)}` : tail;
}

/** 6.0.2: the IPv6 sentence speaks about a p2 leak only. `p7` (another app's fake-IP pool answering our
 * lookups) has nothing to do with IPv6, so quoting it there was a contradiction on the card. */
export function triggerHasP2(trigger: string): boolean {
  return trigger.split("+").some((probe) => probe.trim() === "p2");
}

/** The single plain-language line the card shows before the buttons. A kill that cannot carry IPv6 says so
 * in one clause instead of promising a clean result. */
export function killConsequenceKey(kill: KillOfferDto): MessageKey {
  if (triggerHasP2(kill.trigger) && !kill.carryV6) return "ck.killActionV6";
  return "ck.killAction";
}
