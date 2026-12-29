import type { KillCandidateDto, KillOfferDto } from "../lib/ipc";
import { useI18n } from "../lib/i18n";
import type { MessageKey } from "../lib/i18n";
import { Dot, GhostButton, Tag } from "./Primitives";

/**
 * H2 补位中心 — 强杀申请卡搬家（2.3.2 逐字语义，只展示不改判定）。
 *
 * The five elements (identity, trigger, what it can/cannot fix, consequence, quota), the silent-refusal
 * wording, the "Ask again" entry and the result / re-check / rollback lines are carried over from 2.3.2
 * `ui/src/views/Checks.tsx` and its `ck.kill*` dictionary verbatim. Every action button is disabled and
 * marked "未实现登记": this build does not carry j4.8's decision logic and must never auto-execute it.
 */
export function ForceKillCard({ kill }: { kill: KillOfferDto | null | undefined }) {
  const { t } = useI18n();

  return (
    <section className="card mb-5" data-zone="relay-kill-card">
      <div className="flex flex-wrap items-center gap-2 px-2 text-[12.5px]">
        <Dot tone={kill && kill.result === "ok" ? "ok" : "warn"} size={6} />
        <span className="text-ink">{t("ck.killTitle")}</span>
        <Tag tone="warn">{t("zone.relay.unimplemented")}</Tag>
        <span className="ml-auto text-[11px] tabular-nums text-faint">{kill?.since || "—"}</span>
      </div>
      <div className="px-2 pt-1 text-[11px] leading-relaxed text-faint">{t("zone.relay.killOnlyDisplay")}</div>

      {kill && kill.candidates?.length > 0 ? (
        <div className="mt-1 px-2 text-[12px] leading-relaxed text-muted">
          <div className="text-faint">{t("ck.killDevicesTitle", { n: String(kill.candidates.length) })}</div>
          {kill.candidates.map((candidate: KillCandidateDto) => (
            <div key={candidate.instanceId}>
              <span className="text-ink">{candidate.friendlyName}</span>
              <span className="text-faint">
                {" · "}
                {candidate.class}
                {" · "}
                {killEvidenceText(candidate.evidence, t)}
              </span>
              {candidate.stale ? (
                <div className="text-faint">{t("ck.killDeviceStale")}</div>
              ) : !candidate.carriesDefault && candidate.class === "foreign" ? (
                <div className="text-faint">{t("ck.killDeviceOffPath")}</div>
              ) : null}
            </div>
          ))}
        </div>
      ) : null}

      {kill?.state === "offered" ? (
        <>
          {/* K3.2: identity · trigger · what it can and cannot fix · what it costs · how often. */}
          <div className="mt-1 px-2 text-[12px] leading-relaxed text-muted">
            <div>
              {t("ck.killIdentity")
                .replace("{name}", kill.deviceName)
                .replace("{instance}", shortInstance(kill.device))}
            </div>
            <div className="text-faint">{t("ck.killEvidence").replace("{evidence}", kill.evidence || "—")}</div>
            <div className="mt-1">
              {t("ck.killTrigger")
                .replace("{trigger}", kill.trigger)
                .replace("{evidence}", kill.triggerEvidence || "—")}
            </div>
            <div className="mt-1 text-ink">{kill.carryV6 ? t("ck.killCanFix") : t("ck.killCannotFix")}</div>
            <div className="mt-1 text-faint">{t("ck.killConsequence")}</div>
            <div className="text-faint">
              {t("ck.killQuota")
                .replace("{used}", String(kill.appliedThisHour))
                .replace("{limit}", String(kill.limitThisHour))}
            </div>
          </div>
          <div className="mt-2 flex flex-wrap items-center gap-1 px-2">
            <GhostButton onClick={() => undefined} disabled title={t("ck.killApproveTitle")} className="whitespace-nowrap">
              {t("ck.killApprove")} · {t("zone.relay.killCardNote")}
            </GhostButton>
            <GhostButton onClick={() => undefined} disabled title={t("ck.killRejectTitle")} className="whitespace-nowrap">
              {t("ck.killReject")}
            </GhostButton>
          </div>
        </>
      ) : null}

      {kill?.state === "executing" ? (
        <div className="px-2 pt-1 text-[12px] text-muted">{t("ck.killRunning")}</div>
      ) : null}

      {kill && kill.state !== "offered" && kill.state !== "executing" ? (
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
          {/* Review 1: a refusal is session-only, so "Ask again" must stay visible even while disabled here. */}
          {!kill.result && kill.skipReason === "silenced" ? (
            <div className="mt-1">
              <GhostButton onClick={() => undefined} disabled title={t("ck.killReofferTitle")} className="whitespace-nowrap">
                {t("ck.killReoffer")}
              </GhostButton>
            </div>
          ) : null}
        </div>
      ) : null}

      {kill?.restore ? (
        <div className="mt-2 px-2">
          <GhostButton onClick={() => undefined} disabled title={t("ck.killRestoreTitle")} className="whitespace-nowrap">
            {t("ck.killRestore")}
          </GhostButton>
        </div>
      ) : null}
    </section>
  );
}

function shortInstance(instanceId: string): string {
  const tail = instanceId.split("\\").pop() ?? instanceId;
  return tail.length > 12 ? `…${tail.slice(-12)}` : tail;
}

function killResultKey(result: string): MessageKey {
  if (result === "ok") return "ck.killResult.ok";
  if (result === "rolled-back") return "ck.killResult.rolled-back";
  if (result === "rollback-failed") return "ck.killResult.rollback-failed";
  if (result === "kill-failed") return "ck.killResult.kill-failed";
  return "ck.killResult.refused";
}

function killSkipKey(reason: string): MessageKey {
  if (reason === "no-leak") return "ck.killSkip.no-leak";
  if (reason === "upstream-down") return "ck.killSkip.upstream-down";
  if (reason === "patching") return "ck.killSkip.patching";
  if (reason === "cooling") return "ck.killSkip.cooling";
  if (reason === "capped") return "ck.killSkip.capped";
  if (reason === "silenced") return "ck.killSkip.silenced";
  if (reason === "restored") return "ck.killSkip.restored";
  if (reason === "foreign-no-default-route") return "ck.killSkip.foreign-no-default-route";
  return "ck.killSkip.no-foreign-device";
}

const KILL_EVIDENCE_KEY: Array<[string, MessageKey]> = [
  ["name-not-ours", "ck.killEv.nameNotOurs"],
  ["foreign-holder", "ck.killEv.foreignHolder"],
  ["route-holds-default", "ck.killEv.routeHoldsDefault"],
  ["desc-other-product", "ck.killEv.descOtherProduct"],
  ["own-core-running", "ck.killEv.ownCoreRunning"],
  ["stale-node", "ck.killEv.staleNode"],
];

function killEvidenceText(evidence: string, t: (key: MessageKey) => string): string {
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
