import { useState } from "react";
import { copyText } from "../lib/ipc";
import type {
  AdaptersDto,
  ConfigDto,
  ConnectionsDto,
  ProbeDto,
  SnapshotDto,
  StatusSnapshot,
} from "../lib/ipc";
import {
  countryTag,
  egressAdapter,
  egressPath,
  followSentence,
  formatRate,
  formatStamp,
  headline,
  hotspotEndpoint,
  presetLabel,
  presetOptions,
  probeTone,
  serviceIsRunning,
  shortLease,
  upstreamLabel,
} from "../lib/derive";
import { useI18n } from "../lib/i18n";
import type { Translate } from "../lib/i18n";
import { useRate } from "../lib/useRate";
import { Dot, CodeTag, GhostButton, Metric, PrimaryButton, Segmented, Sparkline, Tag } from "../components/Primitives";
import { FeedbackBar } from "../components/FeedbackBar";
import type { Feedback } from "../App";

interface Actions {
  feedback: Feedback | null;
  busy: string;
  onSetPreset: (preset: string) => void;
  onTogglePause: (paused: boolean) => void;
  onDismissFeedback: () => void;
  onStartService: () => void;
}

export function Overview({
  snapshot,
  adapters,
  config,
  connections,
  connectionsError,
  probe,
  probing,
  probeError,
  onRefreshProbe,
  onRecovery,
  recoveryNote,
  actions,
}: {
  snapshot: SnapshotDto | null;
  adapters: AdaptersDto | null;
  config: ConfigDto | null;
  connections: ConnectionsDto | null;
  connectionsError: string;
  probe: ProbeDto | null;
  probing: boolean;
  /** Set when the probe command itself threw, so both cards can say why instead of a dash. */
  probeError: string;
  onRefreshProbe: () => void;
  onRecovery: () => void;
  recoveryNote: string;
  actions: Actions;
}) {
  const { t } = useI18n();
  const [copied, setCopied] = useState(false);
  const status = snapshot?.status;
  const present = snapshot?.statusPresent ?? false;
  const preset = config?.rulesPreset || status?.preset || "";
  const paused = config ? !config.tunEnabled : false;
  // One answer for the headline and the Path card, so a healthy tunnel can never be labelled "direct" here
  // while the headline says it is carrying traffic through the upstream.
  const path = status ? egressPath(status, config, preset, paused) : "direct";
  const head = headline({ present, status: status ?? emptyStatus() }, t, path);
  const follow = status ? followSentence(status, t) : null;
  const egress = status ? egressAdapter(adapters, status) : null;
  const endpoint = status ? hotspotEndpoint(status, config?.hotspotProxyPort ?? 8899) : "";
  const rate = useRate(connections);

  // Self-help gate: show the start button only when the service is stopped (or transitional) and the controller
  // is not answering. A `recovery-required` service keeps its own recovery entry, so the button does not
  // compete with it. Once the snapshot reports Running, the button disappears.
  const running = serviceIsRunning(status?.service ?? "");
  const startingService = actions.busy === "service";
  const serviceDown =
    present && status?.service !== "recovery-required" && (!running || status?.controller === false);

  const copy = async () => {
    if (endpoint.length === 0) return;
    try {
      await copyText(endpoint);
      setCopied(true);
      window.setTimeout(() => setCopied(false), 1600);
    } catch {
      setCopied(false);
    }
  };

  return (
    <div className="max-w-[780px]">
      <div className="flex items-center justify-between gap-2">
        <div className="flex min-w-0 items-center gap-2">
          <Dot tone={head.tone} />
          <span className="text-[13px] text-ink">{head.text}</span>
          <span className="text-[11.5px] tabular-nums text-faint">{formatStamp(status?.time ?? "")}</span>
        </div>
        {serviceDown ? (
          <PrimaryButton
            onClick={actions.onStartService}
            disabled={startingService}
            title={t("ov.startServiceTitle")}
          >
            {startingService ? t("ov.startingService") : t("ov.startService")}
          </PrimaryButton>
        ) : null}
      </div>

      {follow ? (
        <div
          className="mt-2 flex items-center gap-2 text-[11.5px] text-muted"
          title={follow.detail || undefined}
        >
          <Dot tone={follow.tone} size={6} />
          <span>{follow.text}</span>
        </div>
      ) : null}

      {/*
        Three addresses, three different facts: what the world sees, what China sees, what the NIC has.
        This is the one grouped surface in the window — a single #F9FAFB panel, no border, no shadow —
        because these three numbers are the whole point of the page.
      */}
      <div className="mt-8 rounded-xl bg-panel px-6 py-5">
        <div className="grid grid-cols-3 gap-6">
          <Metric
            label={t("ov.exitIp")}
            value={probeValue(probe, probing, probeError, "proxy", t)}
            note={probeNote(probe, probing, probeError, "proxy", t)}
            title={probe?.detail || probeError || undefined}
            labelTrailing={
              probe?.proxyCountry ? (
                <CodeTag title={probe.proxyCountry}>{countryTag(probe.proxyCountry)}</CodeTag>
              ) : undefined
            }
          />
          <Metric
            label={t("ov.directIp")}
            value={probeValue(probe, probing, probeError, "direct", t)}
            note={probeNote(probe, probing, probeError, "direct", t)}
            title={probe?.detail || probeError || undefined}
          />
          <Metric
            label={t("ov.machineIp")}
            level="secondary"
            value={egress?.ipv4 || "—"}
            note={egress ? `${egress.name} · /${egress.prefixLen}` : t("ov.noEgress")}
            title={egress ? `${egress.description} · ifIndex ${egress.ifIndex}` : undefined}
          />
        </div>
      </div>

      <div className="mt-8 grid grid-cols-3 gap-6">
        <Metric
          label={t("ov.egressAdapter")}
          level="secondary"
          value={egress?.name || "—"}
          note={status?.outboundInterface ? t("ov.pinned") : t("ov.autoDetected")}
        />
        <Metric
          label={t("ov.lease")}
          level="secondary"
          value={status ? shortLease(status.leaseId) : "—"}
          note={status?.leasePhase ? status.leasePhase : t("ov.noLease")}
          title={status?.leaseId ? t("ov.fullLease", { id: status.leaseId }) : undefined}
        />
        <Metric
          label={t("ov.path")}
          level="secondary"
          value={path === "upstream" ? t("ov.upstream") : t("ov.direct")}
          note={
            status
              ? `${presetLabel(preset, t)} · ${upstreamLabel(status, config, t)}`
              : "—"
          }
          title={status?.preset ? t("ov.preset", { name: status.preset }) : undefined}
        />
      </div>

      <div className="mt-8 flex items-end justify-between gap-8">
        <div className="shrink-0">
          <div className="flex items-baseline gap-2">
            <span className="text-[11px] text-info">↓</span>
            <span className="text-[23px] font-semibold leading-none tracking-[-0.01em] tabular-nums text-ink">
              {formatRate(rate.down)}
            </span>
            <span className="ml-3 text-[11px] text-ok">↑</span>
            <span className="text-[15px] font-medium leading-none tabular-nums text-body">
              {formatRate(rate.up)}
            </span>
          </div>
          <div className="mt-2 text-[11px] text-faint">
            {connectionsError
              ? t("ov.controllerUnavailable", { error: connectionsError })
              : connections
                ? t("ov.activeConnections", {
                    n: connections.active,
                    at: formatStamp(connections.checkedAt),
                  })
                : t("ov.sampling")}
          </div>
        </div>
        <div className="min-w-0 flex-1">
          <Sparkline down={rate.downHistory} up={rate.upHistory} height={46} />
        </div>
      </div>

      {/* The action strip: three quiet controls, no card, no fill — the canvas stays white. */}
      <div className="mt-8 flex flex-wrap items-center gap-3 border-t border-line pt-4">
        <Segmented
          value={preset}
          options={presetOptions(t)}
          onChange={(next) => actions.onSetPreset(next)}
          disabled={actions.busy !== ""}
        />
        <span className="text-[11px] text-line">|</span>
        <GhostButton
          onClick={() => actions.onTogglePause(!paused)}
          disabled={actions.busy !== ""}
          title={paused ? t("ov.resumeTitle") : t("ov.pauseTitle")}
        >
          {actions.busy === "pause"
            ? t("ov.switching")
            : paused
              ? t("ov.resume")
              : t("ov.pause")}
        </GhostButton>
        <GhostButton
          onClick={onRefreshProbe}
          disabled={probing}
          title={t("ov.refreshIpTitle")}
        >
          {probing ? t("ov.probing") : t("ov.refreshIp")}
        </GhostButton>
        {serviceDown ? (
          <GhostButton
            onClick={actions.onStartService}
            disabled={startingService}
            title={t("ov.startServiceTitle")}
          >
            {startingService ? t("ov.startingService") : t("ov.startService")}
          </GhostButton>
        ) : null}
        {paused ? <Tag tone="warn">{t("ov.paused")}</Tag> : null}
      </div>

      <FeedbackBar feedback={actions.feedback} onDismiss={actions.onDismissFeedback} />

      {endpoint ? (
        <button
          type="button"
          onClick={() => void copy()}
          className="reveal mt-6 inline-flex h-8 items-center gap-2 px-2.5 text-[12.5px] tabular-nums text-muted hover:text-ink"
          title={t("ov.hotspotCopyTitle")}
        >
          <Dot tone="warn" size={6} />
          <span>{endpoint}</span>
          <span className="text-[11px] text-faint">
            {copied ? t("common.copied") : t("ov.hotspotHint")}
          </span>
        </button>
      ) : null}

      {status?.recoveryBlocked ? (
        <div className="mt-6 flex items-start gap-3">
          <span className="mt-[5px]">
            <Dot tone="warn" />
          </span>
          <div className="min-w-0">
            <div className="text-[12.5px] leading-5 text-muted">
              {status.recoveryBlockedReason || t("ov.recoveryRefused")}
            </div>
            <div className="mt-1 flex items-center gap-2">
              <GhostButton onClick={onRecovery} title={t("ov.retryRecoveryTitle")}>
                {t("ov.retryRecovery")}
              </GhostButton>
              {recoveryNote ? (
                <span className="text-[11.5px] tabular-nums text-faint">{recoveryNote}</span>
              ) : null}
            </div>
          </div>
        </div>
      ) : null}

      {snapshot && !snapshot.statusPresent && snapshot.statusError ? (
        <div className="mt-8 text-[11.5px] text-faint">{snapshot.statusError}</div>
      ) : null}
    </div>
  );
}

/**
 * The address, or the honest reason there is none.
 *
 * A side that failed reads `unreachable`, never the previous preset's number and never a dash that could be mistaken
 * for "no answer yet": after a preset switch the old value is already gone, and a stale IP next to a switched
 * button is exactly what made the switch look like a no-op.
 */
function probeValue(
  probe: ProbeDto | null,
  probing: boolean,
  probeError: string,
  side: "proxy" | "direct",
  t: Translate,
): string {
  if (probing && !probe) return t("ov.probing");
  if (!probe) return probeError ? t("ov.unreachable") : "—";
  const ip = side === "proxy" ? probe.proxyIp : probe.directIp;
  return ip || t("ov.unreachable");
}

/** The note under a probed address: only the side that actually answered gets a clean sentence. */
function probeNote(
  probe: ProbeDto | null,
  probing: boolean,
  probeError: string,
  side: "proxy" | "direct",
  t: Translate,
): string {
  if (probing && !probe) return t("ov.probing");
  if (!probe) {
    // The long reason (a hot-reload rejection, a refused write) stays on the bottom feedback bar and the
    // tooltip; the tile subtitle only carries the short reachable/unknown status, never that full message.
    return probeError ? t("ov.unreachable") : t("ov.notProbed");
  }
  const ip = side === "proxy" ? probe.proxyIp : probe.directIp;
  if (!ip) {
    // Prefer the side's own reason (a timeout on one route, a dead controller on the other) and fall back to
    // the aggregate detail so a failure is never mute. These are probe-side reasons, not write errors.
    const reason = (side === "proxy" ? probe.proxyError : probe.directError) || probe.detail;
    return reason ? t("ov.probeFailed", { reason }) : t("ov.probeFailedNoReply");
  }
  // The OS default route is the TUN here, so the "direct" path is captured by it and exits through the
  // proxy. Saying so is better than showing two identical addresses with no explanation.
  if (side === "direct" && probe.proxyIp.length > 0 && probe.proxyIp === probe.directIp) {
    return t("ov.sameAsExit");
  }
  const when = probe.cached ? t("ov.cached") : formatStamp(probe.checkedAt);
  const verdict = probeTone(probe.state) === "ok" ? t("ov.answered") : t("ov.partiallyAnswered");
  return `${when} · ${verdict}`;
}


function emptyStatus(): StatusSnapshot {
  return {
    time: "",
    upstream: false,
    adapter: false,
    health: false,
    proxyEnable: 0,
    proxyServer: "",
    mihomoPid: 0,
    preset: "",
    service: "",
    lastError: "",
    activeUpstream: "",
    conflicts: [],
    controller: false,
    hotspotCompat: false,
    hotspotAdapter: "",
    hotspotProxy: "",
    outboundInterface: "",
    leaseId: "",
    leasePhase: "",
    leaseOwner: "",
    recoveryBlocked: false,
    recoveryBlockedReason: "",
    recoveryRequestedAt: "",
    followState: "",
    followTarget: "",
    followMessage: "",
  };
}
