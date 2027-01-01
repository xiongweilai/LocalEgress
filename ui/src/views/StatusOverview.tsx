import type { ReactNode } from "react";
import type { AdaptersDto, CheckDto, ConfigDto, ConnectionsDto, SnapshotDto } from "../lib/ipc";
import type { RepairAction } from "../lib/repair";
import { repairCardFor } from "../lib/repair";
import {
  auditRows,
  egressAdapter,
  egressPath,
  formatStamp,
  guardCoveredLeak,
  publicV6Guarded,
  serviceStoppedHeadline,
  snapshotClock,
  statusZoneState,
  takeoverEvidenceDegraded,
  zoneConclusion,
} from "../lib/derive";
import { useI18n } from "../lib/i18n";
import { openAdapterSettings } from "../lib/win";
import { Dot, GhostButton, Tag } from "../components/Primitives";
import { TakeoverControl } from "../components/TakeoverControl";
import { LiveOverview } from "../components/LiveOverview";

/**
 * v6.0 总览 — the sheet's two-column Bento, drawn from status.json.
 *
 *   row 1  a 7/12 hero (kicker line, one plain-language headline, one sentence of evidence, the one
 *          takeover action) and a 5/12 stack of two equal cards: exit & region, and who owns the network.
 *   row 2  the conditional advice card. It only exists when a probe actually reports a leak — never an
 *          empty frame, never a green "all clean" line sitting under a red one.
 *   row 3  three equal metric cards: upstream, live connections & rate, system proxy.
 *   row 4  the traffic curve, full width.
 *
 * Breakpoint is `md`, not `lg`: the shipped window is 920 px wide, so `lg` would fold the Bento into one
 * column on every machine. Nothing here computes a number; every value is a projection of status.json.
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
  onStartService,
  serviceStarting,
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
  onStartService: () => void;
  serviceStarting: boolean;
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
  // v6.1.3: the live SCM answer outranks both the stale `service` word and a stale `audit.state=checking`.
  const serviceStopped = snapshot !== null && snapshot.serviceRunning === false;
  const staleHeadline = serviceStoppedHeadline(snapshot, t);
  const staleClock = snapshotClock(snapshot);
  const serviceDown = !present || !status?.service || status.service !== "running";
  const takenOver = phase === "taken-over" || phase === "entering";
  // v6.1.4: a landed takeover with a broken evidence chain is amber everywhere — the hero, the title orb
  // and the ownership badge may not stay green while the bottom chain card is warning.
  const evidenceDegraded = takeoverEvidenceDegraded(status);

  const rows = auditRows(report);
  const leaks = rows.filter((row) => row.verdict === "leak");
  // 6.1.0: a v4-only takeover installs the public-IPv6 block, so the direct-v6 path the `p2` row names can no
  // longer complete. The row keeps its verdict in the check table; the hero stops selling a fix already
  // applied, and says "安全接管中 · 公网 IPv6 已临时屏蔽" instead of "发现 1 处泄露".
  const guarded = publicV6Guarded(status);
  const coveredLeak = guardCoveredLeak(leaks.map((row) => row.id), guarded);
  const visibleLeaks = coveredLeak ? [] : leaks;
  const rival = checks.find((item) => item.id === "rival-tun" && item.state === "bad");
  const rivalName = rival ? rival.detail.split("(")[0].trim() || rival.detail : "";
  // 6.0.3: the advice card's own evidence counts as "another tunnel is up" even when the check row has not
  // refreshed yet — otherwise the kicker says two TUNs are online while the badge next to it says 独占中.
  const foreignFake = leaks.some((row) => /reason=foreign-fake-ip/.test(row.evidence));
  const rivalUp = Boolean(rival) || foreignFake;

  // ---- headline: one sentence, plain words, no developer vocabulary.
  const head =
    staleHeadline ??
    (audit?.state === "checking" || checking
      ? t("bento.head.checking")
      : serviceDown
        ? t("bento.head.down")
        : visibleLeaks.length > 0
          ? t("bento.head.leak", { n: visibleLeaks.length })
          : evidenceDegraded
            ? t("bento.head.evidence")
            : guarded
              ? t("bento.head.guarded")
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
                        : t("bento.head.unknown"));

  const headTone: "ok" | "warn" | "bad" | "idle" =
    serviceStopped || visibleLeaks.length > 0 || serviceDown || zone.key === "down"
      ? "bad"
      : evidenceDegraded
        ? "warn"
        : takenOver || zone.key === "safe"
          ? "ok"
          : "idle";
  // The hero's corner wash follows the same tone the dot does, so the two can never disagree.
  const heroGlow =
    headTone === "ok"
      ? "rgba(18, 184, 134, 0.24)"
      : headTone === "bad"
        ? "rgba(229, 72, 77, 0.26)"
        : headTone === "warn"
          ? "rgba(245, 159, 0, 0.22)"
          : "rgba(43, 127, 255, 0.16)";
  const kicker =
    serviceStopped
      ? t("bento.kicker.serviceStopped")
      : evidenceDegraded
        ? t("bento.kicker.evidence")
        : guarded && visibleLeaks.length === 0
          ? t("bento.kicker.guarded")
          : visibleLeaks.length > 0 || rivalUp
            ? t("bento.kicker.leak")
            : takenOver || zone.key === "safe"
              ? t("bento.kicker.active")
              : t("bento.kicker.standby");

  // 6.0.3: whoever is named first is whoever actually holds the route. A machine with a second TUN up is
  // never badged 独占中 — that was the contradiction the release review caught.
  const owner = rivalUp
    ? t("bento.ownerRival", { name: rivalName || t("bento.desc.otherApp") })
    : takenOver
      ? t("bento.ownerTun")
      : status?.upstream && path === "upstream"
        ? t("bento.ownerUpstream")
        : t("bento.ownerNone");

  const ownerBadge = rivalUp
    ? { tone: "bad" as const, text: t("bento.badge.rival") }
    : takenOver && evidenceDegraded
      ? { tone: "warn" as const, text: t("bento.badge.unverified") }
      : takenOver
        ? { tone: "ok" as const, text: t("bento.badge.own") }
        : { tone: "neutral" as const, text: t("bento.badge.idle") };

  // ---- advice: the first unresolved probe decides the card; a leak always names its own fix.
  const firstLeak = visibleLeaks[0];
  const adviceReason =
    firstLeak && /reason=foreign-fake-ip/.test(firstLeak.evidence) ? "foreign-fake-ip" : "";
  const advice = firstLeak ? repairCardFor(firstLeak.id, status, config, adviceReason) : null;
  const showAdvice = !serviceStopped && visibleLeaks.length > 0;

  // The headline already names the count ("发现 1 处泄露"); repeating it under the title said nothing. The
  // sentence under it now says *why* in plain words — the sample address is the evidence a person can check.
  const leakSample = firstLeak?.evidence.match(/(?:foreign-fake|sample=[^;=]+)=([0-9]{1,3}(?:\.[0-9]{1,3}){3})/)?.[1] ?? "";
  const heroDesc =
    serviceStopped
      ? t("bento.desc.serviceStopped", { time: staleClock })
      : evidenceDegraded
        ? t("bento.desc.evidence")
        : guarded && visibleLeaks.length === 0
          ? // 6.1.0: the one sentence a user needs after a guarded takeover — what is off, and when it comes back.
            t("bento.desc.guarded")
        : firstLeak
          ? adviceReason === "foreign-fake-ip"
            ? t("bento.desc.foreignFake", { name: rivalName || t("bento.desc.otherApp"), ip: leakSample || "198.18.x.x" })
            : t("bento.desc.leak", { n: String(visibleLeaks.length) })
          : conclusion?.text ?? t("zone.noCheck");

  const proxyOn = (status?.proxyEnable ?? 0) > 0;
  const downRate = live?.ok ? rateOf(live.downBps) : null;
  const upRate = live?.ok ? rateOf(live.upBps) : null;

  return (
    <div className="w-full">
      {/* ------------------------------------------------------------- row 1 */}
      <section className="grid grid-cols-1 gap-4 md:grid-cols-12">
        <div
          className="atlas-glass atlas-hero md:col-span-7"
          style={{ ["--hero-glow" as string]: heroGlow }}
        >
          <div>
            <div className="mb-4 flex items-center gap-2.5 text-[12px] font-semibold text-muted">
              <Dot tone={headTone} size={9} pulse={headTone !== "idle"} />
              <span className="truncate">{kicker}</span>
            </div>
            <h1 className="m-0 text-[clamp(24px,3vw,31px)] font-bold leading-[1.18] tracking-[-0.028em] text-ink">
              {head}
            </h1>
            <p className="mt-2 max-w-[520px] text-[14px] leading-[1.6] text-body">
              {heroDesc}
            </p>
          </div>

          {/* 主按钮只有一个：接管 / 释放。K1 的 TakeoverControl 仍是唯一控制源；服务未运行时换成启动服务。 */}
          <div className="mt-[22px] flex flex-wrap items-center gap-2.5">
            {serviceStopped ? (
              <GhostButton
                onClick={onStartService}
                disabled={serviceStarting || checking}
                title={t("ov.startServiceTitle")}
                className="atlas-cta"
              >
                {serviceStarting ? t("ov.serviceStarting") : t("ov.startService")}
              </GhostButton>
            ) : (
              <TakeoverControl status={status} onTakeover={onTakeover} busy={takeoverBusy} emphasis bare />
            )}
            <button
              type="button"
              onClick={onCheckNow}
              disabled={checking || !present || serviceStopped || serviceStarting}
              title={t("zone.checkNow")}
              className="inline-flex h-9 items-center gap-2 rounded-full border border-line bg-[var(--row-hover)] px-[18px] text-[13px] font-semibold text-ink transition-transform duration-150 hover:-translate-y-px hover:shadow-[var(--shadow)] disabled:opacity-50"
            >
              {checking ? t("zone.checking") : t("zone.checkNow")}
            </button>
            <button
              type="button"
              onClick={onOpenLink}
              className="rounded-full border border-line px-3.5 py-[7px] text-[12px] text-body transition-colors hover:text-ink"
            >
              {t("zone.nav.link")} →
            </button>
          </div>
        </div>

        <div className="grid gap-4 md:col-span-5 md:grid-rows-2">
          <section className="atlas-glass flex min-w-0 flex-col justify-between px-5 py-[18px]">
            <div className="mb-2.5 flex items-center justify-between gap-2 text-[12px] font-semibold text-muted">
              <span className="truncate">{`${t("bento.exit")} · ${t("bento.region")}`}</span>
              {report?.exitCountry ? (
                <Tag tone="ok">{report.exitCountry}</Tag>
              ) : (
                <Tag>{t("bento.badge.idle")}</Tag>
              )}
            </div>
            <div>
              <div
                className="truncate text-[24px] font-bold leading-tight tracking-[-0.02em] tabular-nums text-ink"
                title={report?.exitIp || ""}
              >
                {report?.exitIp || "—"}
              </div>
              <div className="mt-1.5 truncate text-[12px] text-muted">
                {report
                  ? `${t("bento.region")} · ${report.finishedAt ? formatStamp(report.finishedAt) : "—"}`
                  : t("bento.exitNone")}
              </div>
            </div>
          </section>

          <section className="atlas-glass flex min-w-0 flex-col justify-between px-5 py-[18px]">
            <div className="mb-2.5 flex items-center justify-between gap-2 text-[12px] font-semibold text-muted">
              <span className="truncate">{t("bento.owner")}</span>
              <Tag tone={ownerBadge.tone}>{ownerBadge.text}</Tag>
            </div>
            <div>
              <div
                className={`truncate text-[24px] font-bold leading-tight tracking-[-0.02em] ${rivalUp || evidenceDegraded ? "text-warn" : "text-ink"}`}
                title={rival ? rival.detail : owner}
              >
                {owner}
              </div>
              <div className="mt-1.5 truncate text-[12px] text-muted" title={egress?.name ?? ""}>
                {egress ? `${egress.name} · ${egress.ipv4 || "—"}` : t("ov.noEgress")}
              </div>
            </div>
          </section>
        </div>
      </section>

      {/* --------------------------------------------------- conditional advice */}
      {showAdvice ? (
        <section className="atlas-advice mt-4 flex flex-wrap items-center justify-between gap-4 rounded-[20px] border px-5 py-4">
          <div className="min-w-[220px] flex-1">
            <div className="mb-[3px] text-[14px] font-semibold text-ink">
              {advice ? t(advice.title) : conclusion?.text ?? t("zone.noCheck")}
            </div>
            <div className="text-[12.5px] text-body">
              {advice
                ? advice.action === "ipv6-guide"
                  ? t("repair.ipv6Guide")
                  : t(advice.what)
                : t("bento.adviceLeak", { n: visibleLeaks.length })}
            </div>
          </div>
          <div className="flex flex-wrap items-center gap-2">
            {/* 6.0.3: a v6 leak with a v4-only tunnel used to offer `takeover`, which the service answered by
                taking over, re-reading the same leak and rolling back — a button that looked dead. The card now
                offers the two things that do work: Windows' own adapter list and a re-check. */}
            {advice && advice.action === "ipv6-guide" ? (
              <>
                <GhostButton onClick={() => void openAdapterSettings()} title={t("common.openAdapter")}>
                  {t("common.openAdapter")}
                </GhostButton>
                <GhostButton onClick={onCheckNow} disabled={checking}>
                  {t("repair.recheck")}
                </GhostButton>
              </>
            ) : advice && advice.action ? (
              <GhostButton danger onClick={() => onRepairAction(advice.action)}>
                {t("bento.openRepair")}
              </GhostButton>
            ) : null}
            <GhostButton onClick={onOpenChecklist}>{t("zone.nav.repair")}</GhostButton>
          </div>
        </section>
      ) : null}

      {/* ------------------------------------------------------------- row 3 */}
      <section className="mt-4 grid grid-cols-1 gap-4 sm:grid-cols-2 md:grid-cols-3">
        <Metric
          label={t("ov.activeUpstream")}
          value={status?.activeUpstream || "—"}
          note={status?.upstream ? t("ov.answered") : t("ov.unreachable")}
          trailing={<Dot tone={status?.upstream ? "ok" : "bad"} size={7} />}
        />
        <Metric
          label={t("zone.hub.metric.conn")}
          value={
            downRate && upRate
              ? `↓ ${downRate} · ↑ ${upRate}`
              : connections
                ? String(connections.active)
                : "—"
          }
          note={connections ? t("bento.conns", { n: connections.active }) : t("ov.standbyNoController")}
          trailing={<Tag>{connections ? String(connections.active) : "0"}</Tag>}
        />
        <Metric
          label={t("zone.hub.metric.proxy")}
          value={proxyOn ? status?.proxyServer || t("zone.hub.proxyOn") : t("zone.hub.proxyOff")}
          note={proxyOn ? status?.proxyServer || "" : status?.outboundInterface || ""}
          trailing={<Tag tone={proxyOn ? "ok" : "neutral"}>{proxyOn ? t("zone.hub.proxyOn") : t("zone.hub.proxyOff")}</Tag>}
        />
      </section>

      {/* ------------------------------------------------------------- row 4 */}
      <LiveOverview status={status} report={report} />
    </div>
  );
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

function Metric({
  label,
  value,
  note,
  trailing,
}: {
  label: string;
  value: string;
  note: string;
  trailing?: ReactNode;
}) {
  return (
    <div className="atlas-glass min-w-0 px-[18px] py-4">
      <div className="mb-2.5 flex items-center justify-between gap-2 text-[12px] font-semibold text-muted">
        <span className="truncate" title={label}>
          {label}
        </span>
        {trailing}
      </div>
      <div className="truncate text-[18px] font-bold leading-tight tracking-[-0.015em] tabular-nums text-ink" title={value}>
        {value}
      </div>
      <div className="mt-1 truncate text-[12px] text-muted" title={note}>
        {note || "—"}
      </div>
    </div>
  );
}
