import { useState } from "react";
import type { ConfigDto, StatusSnapshot } from "../lib/ipc";
import { repairCardFor, type RepairAction } from "../lib/repair";
import { openAdapterSettings } from "../lib/win";
import { useI18n } from "../lib/i18n";
import type { MessageKey } from "../lib/i18n";
import { GhostButton, Tag } from "./Primitives";

/**
 * L — one repair card per leaked probe, opened from the check table row. Three tiers only:
 * L1 one-click (with what happens and how to roll back), L2 consent first (with chance and side effects),
 * L3 cannot fix here — the three-part "what / why / where" guide, then Re-check.
 */
export function RepairCard({
  probe,
  status,
  config,
  known,
  reason = "",
  onAction,
  onRecheck,
  busy,
}: {
  probe: string;
  status: StatusSnapshot | null | undefined;
  config: ConfigDto | null | undefined;
  known: boolean;
  /** The probe's machine reason word; it decides whether p7 is a compatibility or a competing-TUN case. */
  reason?: string;
  onAction: (action: RepairAction) => void;
  onRecheck: () => void;
  busy: boolean;
}) {
  const { t } = useI18n();
  const [open, setOpen] = useState(false);
  const [armed, setArmed] = useState(false);
  const spec = repairCardFor(probe, status, config, reason);
  const tierKey = `repair.tier${spec.tier}` as MessageKey;

  return (
    <div className="mt-1 w-full border-t border-[var(--stroke)]/50 pt-1.5" data-repair={probe} data-tier={spec.tier}>
      <div className="flex flex-wrap items-center gap-2 text-[11px]">
        <GhostButton onClick={() => setOpen((value) => !value)} title={t(spec.title)}>
          {open ? t("repair.cancel") : t("repair.title")}
        </GhostButton>
        <Tag tone={spec.tier === 1 ? "ok" : spec.tier === 2 ? "warn" : "info"}>{t(tierKey)}</Tag>
        {spec.j ? <span className="font-mono text-faint">{spec.j}</span> : null}
        {known ? <Tag tone="warn">{t("repair.known")}</Tag> : null}
      </div>
      {open ? (
        <div className="mt-1.5 rounded-lg border border-[var(--stroke)] bg-[var(--card)] px-2.5 py-2 text-[11.5px] text-muted">
          <div className="mb-1 font-medium text-ink">{t(spec.title)}</div>
          {/* v6.0.3: when no in-app fix exists, the card says so in one sentence first, then offers the two
              doors that actually work — Windows' adapter list and a re-check. No dead "confirm" button. */}
          {spec.action === "ipv6-guide" ? (
            <div className="mb-1.5 rounded-md bg-[var(--row-hover)] px-2 py-1.5 text-[12px] leading-relaxed text-ink">
              {t("repair.ipv6Guide")}
            </div>
          ) : null}
          <div><span className="text-faint">{t("repair.what")}: </span>{t(spec.what)}</div>
          <div><span className="text-faint">{t("repair.why")}: </span>{t(spec.why)}</div>
          <div><span className="text-faint">{t("repair.where")}: </span>{t(spec.where)}</div>
          {spec.act ? <div className="mt-1"><span className="text-faint">{t("repair.do")}: </span>{t(spec.act)}</div> : null}
          {spec.chance ? <div><span className="text-faint">{t("repair.chance")}: </span>{t(spec.chance)}</div> : null}
          {spec.rollback ? <div><span className="text-faint">{t("repair.rollback")}: </span>{t(spec.rollback)}</div> : null}
          <div className="mt-1.5 flex flex-wrap items-center gap-2">
            {spec.action === "ipv6-guide" ? (
              <GhostButton
                data-repair-action="ipv6-guide"
                onClick={() => void openAdapterSettings()}
                title={t("common.openAdapter")}
              >
                {t("common.openAdapter")}
              </GhostButton>
            ) : spec.action ? (
              <GhostButton
                data-repair-action={spec.action}
                disabled={busy}
                onClick={() => {
                  if (spec.twoStep && !armed) {
                    setArmed(true);
                    return;
                  }
                  setArmed(false);
                  onAction(spec.action);
                }}
              >
                {spec.twoStep && !armed
                  ? spec.action === "open-relay"
                    ? t("repair.openRelay")
                    : t("repair.confirm")
                  : t("repair.confirm")}
              </GhostButton>
            ) : null}
            <GhostButton onClick={onRecheck} disabled={busy}>{t("repair.recheck")}</GhostButton>
          </div>
        </div>
      ) : null}
    </div>
  );
}
