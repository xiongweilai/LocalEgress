import type { AdaptersDto, CheckDto, ConfigDto, ConnectionsDto, SnapshotDto } from "../lib/ipc";
import type { RepairAction } from "../lib/repair";
import { repairCardFor } from "../lib/repair";
import {
  auditRows,
  egressAdapter,
  egressPath,
  formatStamp,
  statusZoneState,
  zoneConclusion,
} from "../lib/derive";
import { useI18n } from "../lib/i18n";
import { Dot, GhostButton, Tag } from "../components/Primitives";
import { TakeoverControl } from "../components/TakeoverControl";
import { LiveOverview } from "../components/LiveOverview";
import { ProgressStage } from "../components/ProgressStage";

/**
 * v6.0 总览 — a Bento dashboard, not a wall of framed rows.
 *
 *   row 1  60% hero (state dot + plain-language headline + one big action + a light re-check) and 40%
 *           two compact cards: exit address & region, and who currently owns the network.
 *   row 2  three light metrics: upstream, live connections & rate, system proxy.
 *   row 3  advice, only when there is something real to do — the card comes from `repairCardFor`, so a
 *           lookup answered by *another* tunnel (`reason=foreign-fake-ip`) points at that tunnel instead of
 *           offering the compatibility switch, which could not have caused it.
 *   row 4  the traffic curve (`LiveOverview` keeps its own standby/no-data sentence).
 *
 * Every number is a projection of status.json; the takeover button is still the single `TakeoverControl`
 * the K1 contract counts, only drawn with `.atlas-cta` when it is the hero action.
 */
export function StatusOverview({
  snapshot,
  adapters,
  config,
  connections,
  checks,
  onCheckNow,
  checking,
  onOpenChecklist,
  onOpenLink,
  onRepairAction,
  onTakeover,
  takeoverBusy,
}: {
  snapshot: SnapshotDto | null;
  adapters: AdaptersDto | null;
  config: ConfigDto | null;
  connections: ConnectionsDto | null;
  checks: CheckDto[];
  onCheckNow: () => void;
  checking: boolean;
  onOpenChecklist: () => void;
  onOpenLink: () => void;
  onRepairAction: (action: RepairAction) => void;
  onTakeover: (intent: "takeover" | "release") => void;
  takeoverBusy: boolean;
}) {
  const { t } = useI18n();
  const status = snapshot?.status ?? null;
  const present = snapshot?.statusPresent ?? false;
  const audit = status?.audit ?? null;
  const zone = statusZoneState(status);
  const conclusion = present ? zoneConclusion(status, t) : null;
  const report = audit?.last ?? null;
  const preset = config?.rulesPreset || status?.preset || "";
  const paused = config ? !config.tunEnabled : false;
  const path = status ? egressPath(status, config, preset, paused) : "direct";
  const egress = status ? egressAdapter(adapters, status) : null;
  const phase = status?.takeover?.phase ?? "";
  const live = status?.live;
  const serviceDown = !present || !status?.service || status.service !== "running";
  const takenOver = phase === "taken-over" || phase === "entering";

  const rows = auditRows(report);
  const leaks = rows.filter((row) => row.verdict === "leak");
  const rival = checks.find((item) => item.id === "rival-tun" && item.state === "bad");
  const rivalName = rival ? rival.detail.split("(")[0].trim() || rival.detail : "";

  // ---- headline: one sentence, plain words, no developer vocabulary.
  const head =
    audit?.state === "checking" || checking
      ? t("bento.head.checking")
      : serviceDown
        ? t("bento.head.down")
        : leaks.length > 0
          ? t("bento.head.leak", { n: leaks.length })
          : takenOver
            ? t("bento.head.takenOver")
            : zone.key === "safe"
              ? t("bento.head.safe")
              : zone.key === "down"
                ? t("bento.head.down")
                : rival
                  ? t("bento.head.standbyOther")
                  : present
                    ? t("bento.head.standby")
                    : t("bento.head.unknown");

  const headTone = leaks.length > 0 || serviceDown || zone.key === "down" ? "bad" : takenOver || zone.key === "safe" ? "ok" : "idle";

  const owner = takenOver
    ? t("bento.ownerTun")
    : rival
      ? t("bento.ownerRival", { name: rivalName })
      : status?.upstream && path === "upstream"
        ? t("bento.ownerUpstream")
        : t("bento.ownerNone");

  // ---- advice: the first unresolved probe decides the card; a leak always names its own fix.
  const firstLeak = leaks[0];
  const adviceReason =
    firstLeak && /reason=foreign-fake-ip/.test(firstLeak.evidence) ? "foreign-fake-ip" : "";
  const advice = firstLeak ? repairCardFor(firstLeak.id, status, config, adviceReason) : null;
  const showAdvice = leaks.length > 0 || zone.key === "down" || serviceDown;

  const proxyOn = (status?.proxyEnable ?? 0) > 0;

  return (
    <div className="mx-auto max-w-[980px]">
      {/* ------------------------------------------------------------- row 1 */}
      <section className="grid grid-cols-1 gap-3 lg:grid-cols-12">
        <div className="atlas-glass flex flex-col p-6 lg:col-span-7">
          <div className="flex items-center gap-2 text-[11px] tracking-[0.04em] text-faint">
            <Dot tone={headTone} size={6} />
            <span>{t("zone.nav.overview")}</span>
            {status?.time ? <span className="ml-auto tabular-nums">{formatStamp(status.time)}</span> : null}
          </div>

          <div className="mt-4 flex items-start gap-3">
            <span className="atlas-beacon mt-1.5" style={{ color: beaconColor(headTone) }}>
              <i />
            </span>
            <div className="min-w-0">
              <h1 className="text-[22px] font-medium leading-tight tracking-[-0.01em] text-ink">{head}</h1>
              <p className="mt-1.5 text-[13px] leading-relaxed text-muted">
                {conclusion?.text ?? t("zone.noCheck")}
              </p>
            </div>
          </div>

          {/* 主按钮只有一个：接管 / 释放。K1 的 TakeoverControl 仍是唯一控制源。 */}
          <div className="mt-5 flex flex-wrap items-center gap-2">
            <TakeoverControl
              status={status}
              onTakeover={onTakeover}
              busy={takeoverBusy}
              emphasis
            />
            <button
              type="button"
              onClick={onCheckNow}
              disabled={checking || !present}
              title={t("zone.checkNow")}
              className="btn-ghost inline-flex h-9 items-center gap-2 px-3.5 text-[12px]"
            >
              {checking ? <span className="atlas-spinner" aria-hidden /> : null}
              {checking ? t("zone.checking") : t("zone.checkNow")}
            </button>
            <button
              type="button"
              onClick={onOpenLink}
              className="reveal text-[11.5px] text-faint underline-offset-2 hover:text-muted hover:underline"
            >
              {t("zone.nav.link")} →
            </button>
          </div>

          {checking ? (
            <div className="mt-4">
              <ProgressStage
                title={t("stage.check")}
                detail={t("stage.checkDetail")}
                tone="mint"
                className="max-w-full"
              />
            </div>
          ) : null}

          <div className="mt-auto pt-4 text-[11px] tabular-nums text-faint">
            {audit && audit.state.length > 0 ? t("zone.lastCheck") : t("zone.auditOff")}
            {report?.finishedAt ? ` · ${formatStamp(report.finishedAt)}` : ""}
            {audit?.expired ? <Tag tone="warn">{t("zone.expired")}</Tag> : null}
          </div>
        </div>

        <div className="grid gap-3 lg:col-span-5">
          <section className="atlas-glass flex flex-col justify-between p-5">
            <div className="text-[10.5px] uppercase tracking-[0.08em] text-faint">{t("bento.exit")}</div>
            <div className="mt-2 truncate font-mono text-[20px] leading-none text-ink" title={report?.exitIp || ""}>
              {report?.exitIp || "—"}
            </div>
            <div className="mt-2 flex items-center gap-2">
              {report?.exitCountry ? <Tag tone="neutral">{report.exitCountry}</Tag> : null}
              <span className="text-[11px] text-faint">
                {report ? `${t("bento.region")} · ${report.finishedAt ? formatStamp(report.finishedAt) : "—"}` : t("bento.exitNone")}
              </span>
            </div>
          </section>

          <section className="atlas-glass flex flex-col justify-between p-5">
            <div className="text-[10.5px] uppercase tracking-[0.08em] text-faint">{t("bento.owner")}</div>
            <div
              className={`mt-2 text-[15px] font-medium leading-snug ${rival ? "text-warn" : "text-ink"}`}
              title={rival ? rival.detail : ""}
            >
              {owner}
            </div>
            <div className="mt-2 truncate text-[11px] text-faint" title={egress?.name ?? ""}>
              {egress ? `${egress.name} · ${egress.ipv4 || "—"}` : t("ov.noEgress")}
            </div>
          </section>
        </div>
      </section>

      {/* ------------------------------------------------------------- row 2 */}
      <section className="mt-3 grid gap-3 sm:grid-cols-3">
        <Metric
          label={t("ov.activeUpstream")}
          value={status?.activeUpstream || "—"}
          note={status?.upstream ? t("ov.answered") : t("ov.unreachable")}
        />
        <Metric
          label={t("zone.hub.metric.conn")}
          value={connections ? String(connections.active) : t("ov.standbyNoController")}
          note={live?.ok ? `↑ ${rateOf(live.upBps)} · ↓ ${rateOf(live.downBps)}` : t("ov.sampling")}
        />
        <Metric
          label={t("zone.hub.metric.proxy")}
          value={proxyOn ? status?.proxyServer || t("zone.hub.proxyOn") : t("zone.hub.proxyOff")}
          note={proxyOn ? status?.proxyServer || "" : status?.outboundInterface || ""}
        />
      </section>

      {/* ------------------------------------------------------------- row 3 */}
      {showAdvice ? (
        <section className="atlas-glass atlas-advice mt-3 flex flex-wrap items-center gap-3 px-5 py-3.5">
          <Tag tone="bad">{t("bento.advice")}</Tag>
          <div className="min-w-[220px] flex-1">
            <div className="text-[12.5px] text-ink">
              {advice ? t(advice.title) : conclusion?.text ?? t("zone.noCheck")}
            </div>
            <div className="mt-0.5 text-[11.5px] text-muted">
              {advice ? t(advice.what) : t("bento.adviceLeak", { n: leaks.length })}
            </div>
          </div>
          {advice && advice.action ? (
            <GhostButton danger onClick={() => onRepairAction(advice.action)}>
              {t("bento.openRepair")}
            </GhostButton>
          ) : null}
          <GhostButton onClick={onOpenChecklist}>{t("zone.nav.repair")}</GhostButton>
        </section>
      ) : (
        <section className="mt-3 flex items-center gap-2 px-2 text-[11.5px] text-faint">
          <Dot tone="ok" size={5} />
          <span>{t("zone.hub.clean")}</span>
        </section>
      )}

      {/* ------------------------------------------------------------- row 4 */}
      <LiveOverview status={status} report={report} />
    </div>
  );
}

/** Dot colour by tone, kept in one place so the beacon and the ring never drift. */
function beaconColor(tone: "ok" | "warn" | "bad" | "idle" | "unknown"): string {
  if (tone === "ok") return "var(--ok)";
  if (tone === "bad") return "var(--bad)";
  if (tone === "warn") return "var(--warn)";
  return "var(--faint)";
}

function rateOf(value: number | null | undefined): string {
  if (value === null || value === undefined) return "—";
  const units = ["B/s", "KB/s", "MB/s", "GB/s"];
  let n = value;
  let i = 0;
  while (n >= 1024 && i < units.length - 1) {
    n /= 1024;
    i += 1;
  }
  return `${i > 0 && n < 10 ? n.toFixed(1) : Math.round(n)} ${units[i]}`;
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
