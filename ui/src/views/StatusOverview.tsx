import type { AdaptersDto, ConfigDto, ConnectionsDto, SnapshotDto } from "../lib/ipc";
import {
  auditRows,
  capsuleGold,
  egressAdapter,
  egressPath,
  formatStamp,
  statusZoneState,
  zoneConclusion,
} from "../lib/derive";
import { useI18n } from "../lib/i18n";
import type { MessageKey } from "../lib/i18n";
import { Dot, GhostButton, Tag } from "../components/Primitives";
import { TakeoverControl } from "../components/TakeoverControl";
import { LiveOverview } from "../components/LiveOverview";

/**
 * v6.0 总览 — one hero glass card plus four metric cards.
 *
 * The card answers the three questions a person actually opens this window with, in order:
 *
 *   • 谁在管网   — the takeover phase and the core that is really running;
 *   • 安不安全   — the audit's own sentence (never a verdict computed here);
 *   • 下一步点哪 — exactly one next action, chosen from the same status.json the rest of the app reads.
 *
 * Every number is a projection of the snapshot; nothing is estimated. The five-state capsule and the single
 * `TakeoverControl` are the 5.x originals, kept verbatim so the K1 "one control, one status source" contract
 * still holds.
 */
export function StatusOverview({
  snapshot,
  adapters,
  config,
  connections,
  onCheckNow,
  checking,
  onOpenChecklist,
  onOpenDiagnostics,
  onOpenLink,
  onTakeover,
  takeoverBusy,
}: {
  snapshot: SnapshotDto | null;
  adapters: AdaptersDto | null;
  config: ConfigDto | null;
  connections: ConnectionsDto | null;
  onCheckNow: () => void;
  checking: boolean;
  onOpenChecklist: () => void;
  onOpenDiagnostics: () => void;
  onOpenLink: () => void;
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
  const phase = status?.takeover?.phase ?? "";
  const core = status?.coreKind || "—";
  const live = status?.live;

  // 谁在管网: the phase decides the sentence, the core is named beside it.
  const who =
    phase === "taken-over" || phase === "entering"
      ? t("zone.hub.who.tunnel", { core })
      : status?.upstream && path === "upstream"
        ? t("zone.hub.who.upstream", { core })
        : t("zone.hub.who.direct");

  // 下一步点哪: one action, derived from the same facts the capsule uses.
  const leaked = auditRows(report).filter((row) => row.verdict === "leak").length;
  const serviceDown = !present || !status?.service || status.service !== "running";
  const next =
    serviceDown
      ? t("zone.hub.next.start")
      : zone.key === "leak" && leaked > 0
        ? t("zone.hub.next.repair", { n: leaked })
        : phase === "taken-over"
          ? t("zone.hub.next.keep")
          : t("zone.hub.next.check");

  const proxyOn = (status?.proxyEnable ?? 0) > 0;
  const rateOf = (value: number | null | undefined) => {
    if (value === null || value === undefined) return "—";
    const units = ["B/s", "KB/s", "MB/s", "GB/s"];
    let n = value;
    let i = 0;
    while (n >= 1024 && i < units.length - 1) {
      n /= 1024;
      i += 1;
    }
    return `${i > 0 && n < 10 ? n.toFixed(1) : Math.round(n)} ${units[i]}`;
  };

  return (
    <div className="mx-auto max-w-[980px]">
      {/* ---------------------------------------------------------------- hero */}
      <section className="atlas-glass px-7 py-6" data-capsule={capsuleKey}>
        <div className="flex items-center gap-2 text-[11.5px] tracking-[0.03em] text-faint">
          <Dot tone={zone.tone} size={6} />
          <span>{t("zone.checklist.projection")}</span>
          {status?.time ? <span className="ml-auto tabular-nums">{formatStamp(status.time)}</span> : null}
        </div>

        {/* 五态大胶囊；金色只给真通过（statusZoneState.gold / auditGold）。 */}
        <div className="relative mt-4 flex flex-wrap items-center justify-between gap-4">
          <div className={`gilded-btn zone-${capsuleKey}`}>
            <div className="gilded-core">
              <span className="rdot" />
              <span className="gilded-text">{t(`zone.capsule.${zone.key}` as MessageKey)}</span>
            </div>
          </div>
          {/* K1/K2: one active-takeover entry, same status source as the repair center. */}
          <TakeoverControl status={status} onTakeover={onTakeover} busy={takeoverBusy} />
        </div>

        {/* 三问三答：谁在管网 / 安不安全 / 下一步点哪 */}
        <div className="mt-5 grid gap-3 sm:grid-cols-3">
          <Answer label={t("zone.hub.who")} text={who} />
          <Answer
            label={t("zone.hub.safe")}
            text={conclusion?.text ?? t("zone.noCheck")}
            tone={zone.tone}
          />
          <Answer label={t("zone.hub.next")} text={next} tone="warn" />
        </div>

        <div className="mt-5 flex flex-wrap items-center gap-2">
          <GhostButton onClick={onCheckNow} disabled={checking || !present} title={t("zone.checkNow")}>
            {checking ? t("zone.checking") : t("zone.checkNow")}
          </GhostButton>
          <GhostButton onClick={onOpenChecklist}>{t("zone.openChecklist")}</GhostButton>
          <GhostButton onClick={onOpenLink}>{t("zone.nav.link")}</GhostButton>
          <span className="ml-auto text-[11.5px] tabular-nums text-faint">
            {audit && audit.state.length > 0 ? t("zone.lastCheck") : t("zone.auditOff")}
            {report?.finishedAt ? ` · ${formatStamp(report.finishedAt)}` : ` · ${t("zone.noCheck")}`}
            {audit?.expired ? <Tag tone="warn">{t("zone.expired")}</Tag> : null}
          </span>
        </div>
      </section>

      {/* ------------------------------------------------------- four metrics */}
      <section className="mt-4 grid gap-3 sm:grid-cols-2 lg:grid-cols-4">
        <Metric
          label={t("ov.exitIp")}
          value={report?.exitIp || "—"}
          note={report?.exitCountry || ""}
        />
        <Metric
          label={t("ov.activeUpstream")}
          value={status?.activeUpstream || "—"}
          note={status?.upstream ? t("ov.answered") : t("ov.unreachable")}
        />
        <Metric
          label={t("zone.hub.metric.conn")}
          value={connections ? String(connections.active) : t("ov.standbyNoController")}
          note={
            live?.ok
              ? `↑ ${rateOf(live.upBps)} · ↓ ${rateOf(live.downBps)}`
              : t("ov.sampling")
          }
        />
        <Metric
          label={t("zone.hub.metric.proxy")}
          value={proxyOn ? status?.proxyServer || t("zone.hub.proxyOn") : t("zone.hub.proxyOff")}
          note={proxyOn ? status?.proxyServer || "" : status?.outboundInterface || ""}
        />
      </section>

      {/* -------------------------------------------- anomalies, only on a leak */}
      {zone.key === "leak" || zone.key === "down" ? (
        <section
          className="atlas-glass mt-4 flex flex-wrap items-center gap-3 px-5 py-3"
          style={{ borderColor: "rgba(239, 68, 68, 0.35)" }}
        >
          <Tag tone="bad">{t("zone.hub.alerts")}</Tag>
          <span className="min-w-[200px] flex-1 text-[12px] text-muted">{conclusion?.text ?? ""}</span>
          <GhostButton danger onClick={onOpenChecklist}>
            {t("zone.nav.repair")}
          </GhostButton>
        </section>
      ) : (
        <section className="mt-4 flex items-center gap-2 px-2 text-[11.5px] text-faint">
          <Dot tone="ok" size={5} />
          <span>{t("zone.hub.clean")}</span>
        </section>
      )}

      {/* M: only real controller numbers while taken-over; standby shows the explicit no-data sentence. */}
      <LiveOverview status={status} report={report} />

      <section className="mt-4 flex items-center gap-2 px-2 pb-2 text-[11px] text-faint">
        <span>{t("zone.diagnostics")}</span>
        <GhostButton onClick={onOpenDiagnostics}>{t("zone.openDiagnostics")}</GhostButton>
        <span className="ml-auto">{egress ? `${egress.name} · ${egress.ipv4 || "—"}` : t("ov.noEgress")}</span>
      </section>
    </div>
  );
}

function Answer({
  label,
  text,
  tone,
}: {
  label: string;
  text: string;
  tone?: "ok" | "warn" | "bad" | "idle" | "unknown";
}) {
  return (
    <div className="rounded-[14px] bg-[rgba(255,255,255,0.42)] px-3.5 py-3 dark:bg-[rgba(255,255,255,0.05)]">
      <div className="mb-1 flex items-center gap-1.5 text-[10.5px] uppercase tracking-[0.08em] text-faint">
        {tone ? <Dot tone={tone} size={5} /> : null}
        <span>{label}</span>
      </div>
      <div className="text-[12.5px] leading-snug text-ink">{text}</div>
    </div>
  );
}

function Metric({ label, value, note }: { label: string; value: string; note: string }) {
  return (
    <div className="atlas-glass min-w-0 px-4 py-3">
      <div className="truncate text-[10.5px] uppercase tracking-[0.08em] text-faint" title={label}>
        {label}
      </div>
      <div className="mt-1 truncate text-[15px] font-medium tabular-nums text-ink" title={value}>
        {value}
      </div>
      <div className="mt-0.5 truncate text-[10.5px] text-faint" title={note}>
        {note || "—"}
      </div>
    </div>
  );
}
