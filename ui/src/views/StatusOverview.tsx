import type { AdaptersDto, ConfigDto, SnapshotDto } from "../lib/ipc";
import { capsuleGold, egressAdapter, egressPath, formatStamp, statusZoneState, zoneConclusion } from "../lib/derive";
import { useI18n } from "../lib/i18n";
import type { MessageKey } from "../lib/i18n";
import { Dot, GhostButton, SectionLabel, Tag } from "../components/Primitives";
import { TakeoverControl } from "../components/TakeoverControl";
import { LiveOverview } from "../components/LiveOverview";

/**
 * G5 step one — 状态总览 (home). Answers only "现在安不安全".
 *
 * Read-only projection: the five-state capsule, the one-sentence conclusion, the exit summary, the
 * last-check time and its expiry downgrade all come from `status.json` (`audit` block + snapshot).
 * The view computes no verdict of its own; the only action is "立即检查", which asks the service to
 * write a new report, and a link to the check table where the leaks are listed.
 */
export function StatusOverview({
  snapshot,
  adapters,
  config,
  onCheckNow,
  checking,
  onOpenChecklist,
  onOpenDiagnostics,
  onTakeover,
  takeoverBusy,
}: {
  snapshot: SnapshotDto | null;
  adapters: AdaptersDto | null;
  config: ConfigDto | null;
  onCheckNow: () => void;
  checking: boolean;
  onOpenChecklist: () => void;
  onOpenDiagnostics: () => void;
  onTakeover: (intent: "takeover" | "release") => void;
  takeoverBusy: boolean;
}) {
  const { t } = useI18n();
  const status = snapshot?.status ?? null;
  const present = snapshot?.statusPresent ?? false;
  const audit = status?.audit ?? null;
  const zone = statusZoneState(status);
  const gold = capsuleGold(status);
  const capsuleKey = zone.key === "safe" && !gold ? "partial" : zone.key;
  const conclusion = present ? zoneConclusion(status, t) : null;
  const report = audit?.last ?? null;
  const preset = config?.rulesPreset || status?.preset || "";
  const paused = config ? !config.tunEnabled : false;
  const path = status ? egressPath(status, config, preset, paused) : "direct";
  const egress = status ? egressAdapter(adapters, status) : null;

  return (
    <div className="mx-auto max-w-[740px]">
      <div className="pt-4 text-center">
        <div className="flex items-center justify-center gap-2 text-[11.5px] tracking-[0.03em] text-faint">
          <Dot tone={zone.tone} size={6} />
          <span>{conclusion?.text ?? t("zone.noCheck")}</span>
          {status?.time ? <span className="tabular-nums">{formatStamp(status.time)}</span> : null}
        </div>

        {/* 五态大胶囊；金色只给真通过（statusZoneState.gold / auditGold）。 */}
        <div className="relative mt-[18px] flex justify-center">
          <div className={`gilded-btn zone-${capsuleKey}`} data-capsule={capsuleKey}>
            <div className="gilded-core">
              <span className="rdot" />
              <span className="gilded-text">{t(`zone.capsule.${zone.key}` as MessageKey)}</span>
            </div>
          </div>
        </div>

        {/* K1/K2: one active-takeover entry, same status source as Relay Center. */}
        <div className="mt-3 flex justify-center">
          <TakeoverControl status={status} onTakeover={onTakeover} busy={takeoverBusy} />
        </div>

        <div className="mt-3 flex flex-wrap items-center justify-center gap-2 text-[12px] text-muted">
          <span>{audit && audit.state.length > 0 ? t("zone.checklist.projection") : t("zone.auditOff")}</span>
          <GhostButton onClick={onCheckNow} disabled={checking || !present} title={t("zone.checkNow")}>
            {checking ? t("zone.checking") : t("zone.checkNow")}
          </GhostButton>
          <GhostButton onClick={onOpenChecklist}>{t("zone.openChecklist")}</GhostButton>
        </div>

        {/* 上次检查时间与过期降级：过期就不再穿金色，并明说需重新检查。 */}
        <div className="mt-3 flex flex-wrap items-center justify-center gap-2 text-[11.5px] tabular-nums text-faint">
          <span>{t("zone.lastCheck")}</span>
          <span>{report?.finishedAt ? formatStamp(report.finishedAt) : t("zone.noCheck")}</span>
          {audit?.expired ? <Tag tone="warn">{t("zone.expired")}</Tag> : null}
          {report?.trigger ? <span>· {t(`audit.trigger.${report.trigger}` as MessageKey)}</span> : null}
        </div>
      </div>

      {/* 出口摘要：出口 IP/国家、当前上游、物理出口网卡、流量路径，全部读自快照。 */}
      <section className="card mt-[30px]">
        <SectionLabel>{t("zone.exitSummary")}</SectionLabel>
        <div className="grid grid-cols-2 gap-x-6 gap-y-2 px-2 py-2 text-[12px] sm:grid-cols-4">
          <ExitField label={t("ov.exitIp")} value={report?.exitIp || "—"} note={report?.exitCountry || ""} />
          <ExitField label={t("ov.activeUpstream")} value={status?.activeUpstream || "—"} note={status?.upstream ? "up" : "down"} />
          <ExitField label={t("ov.egressMode")} value={path === "upstream" ? t("ov.upstream") : t("ov.direct")} note={status?.outboundInterface || ""} />
          <ExitField label={t("ov.machineIp")} value={egress?.ipv4 || "—"} note={egress?.name || t("ov.noEgress")} />
        </div>
        <div className="flex items-center gap-2 px-2 pb-2 text-[11px] text-faint">
          <span>{t("zone.diagnostics")}</span>
          <GhostButton onClick={onOpenDiagnostics}>{t("zone.openDiagnostics")}</GhostButton>
        </div>
      </section>

      {/* M: only real controller numbers while taken-over; standby shows the explicit no-data sentence. */}
      <LiveOverview status={status} report={report} />
    </div>
  );
}

function ExitField({ label, value, note }: { label: string; value: string; note: string }) {
  return (
    <div className="min-w-0">
      <div className="text-[10.5px] uppercase tracking-[0.08em] text-faint">{label}</div>
      <div className="truncate font-medium tabular-nums text-ink" title={value}>
        {value}
      </div>
      {note ? <div className="truncate text-[10.5px] text-faint" title={note}>{note}</div> : null}
    </div>
  );
}
