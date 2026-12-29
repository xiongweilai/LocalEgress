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
  auditGold,
  auditStandby,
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
  tunStartFailed,
  upstreamLabel,
} from "../lib/derive";
import { useI18n } from "../lib/i18n";
import type { Translate } from "../lib/i18n";
import { useRate } from "../lib/useRate";
import { Dot, CodeTag, GhostButton, Segmented, Sparkline, Spinner, Tag } from "../components/Primitives";
import { FeedbackBar } from "../components/FeedbackBar";
import type { Feedback } from "../App";

interface Actions {
  feedback: Feedback | null;
  busy: string;
  /** First snapshot + config have landed; primary actions may be enabled. */
  ready: boolean;
  /** The first status load stalled past the 5 s boot timeout. */
  bootStuck: boolean;
  onRetryBoot: () => void;
  onSetPreset: (preset: string) => void;
  onTogglePause: (paused: boolean) => void;
  onDismissFeedback: () => void;
  onStartService: () => void;
  /** A recovery request is in flight; the retry button shows it and refuses a second click. */
  recovering: boolean;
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
  // is not answering. A `recovery-required` service keeps its own recovery entry, and a standby audit has no
  // core by design — neither gets a button that would only fight the audit.
  const running = serviceIsRunning(status?.service ?? "");
  const startingService = actions.busy === "service";
  const standby = auditStandby(status);
  const serviceDown =
    present &&
    !standby &&
    status?.service !== "recovery-required" &&
    (!running || status?.controller === false);

  // Capsule third state: gold "connected" only when genuinely healthy — the service's own end-to-end verdict,
  // or an audit that finished, passed seven probes and has not expired. In standby there is no TUN to ask,
  // so the audit is the verdict that counts (the whole point of 2.3.0).
  const controllerUp = status?.controller ?? false;
  const goldByAudit = present && auditGold(status);
  const healthy = goldByAudit || (present && running && controllerUp && head.tone === "ok");
  const capsuleState = paused ? "paused" : healthy ? "connected" : "idle";
  const capsuleText = paused
    ? t("ov.paused")
    : goldByAudit
      ? head.text
      : healthy
        ? t("ov.connected")
        : head.text;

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

  const proxyValue = probeValue(probe, probing, probeError, "proxy", t);
  const proxyNote = probeNote(probe, probing, probeError, "proxy", t);
  const directValue = probeValue(probe, probing, probeError, "direct", t);
  const directNote = probeNote(probe, probing, probeError, "direct", t);

  return (
    <div className="mx-auto max-w-[740px]">
      {/* Centered headline: crumb, state capsule, egress mode. */}
      <div className="pt-3 text-center">
        {!actions.ready ? (
          <>
            <div className="flex items-center justify-center gap-2 text-[11.5px] tracking-[0.03em] text-faint">
              <Spinner size={10} />
              <span>{t("ov.booting")}</span>
            </div>
            <div className="mt-[18px] flex h-[64px] items-center justify-center">
              <div className="gilded-btn" aria-hidden>
                <div className="gilded-core">
                  <span className="rdot" />
                  <span className="gilded-text">{t("ov.booting")}</span>
                </div>
              </div>
            </div>
            {actions.bootStuck ? (
              <div className="mt-4 flex flex-col items-center gap-2">
                <div className="text-[11.5px] text-warn">{t("ov.bootStuck")}</div>
                <div className="flex gap-2">
                  <GhostButton onClick={actions.onRetryBoot}>{t("ov.bootRetry")}</GhostButton>
                  <GhostButton onClick={actions.onStartService} disabled={startingService}>
                    {startingService ? t("ov.startingService") : t("ov.startService")}
                  </GhostButton>
                </div>
              </div>
            ) : null}
          </>
        ) : (
          <>
            <div className="flex items-center justify-center gap-2 text-[11.5px] tracking-[0.03em] text-faint">
              <Dot tone={head.tone} size={6} />
              <span>{head.text}</span>
              {status?.time ? <span className="tabular-nums">{formatStamp(status.time)}</span> : null}
            </div>

            <div className="relative mt-[18px] flex justify-center">
              <div className={`gilded-btn ${capsuleState === "paused" ? "paused" : capsuleState === "idle" ? "idle" : ""}`}>
                <div className="gilded-core">
                  <span className="rdot" />
                  <span className="gilded-text">{capsuleText}</span>
                </div>
              </div>
              {capsuleState === "paused" ? (
                <div className="frost-snow" aria-hidden>
                  <span className="f1">❄︎</span>
                  <span className="f2">❄︎</span>
                  <span className="f3">❄︎</span>
                  <span className="f4">❄︎</span>
                  <span className="f5">❄︎</span>
                  <span className="f6">❄︎</span>
                </div>
              ) : null}
            </div>

            <div className="mt-3 text-[12.5px] text-muted">
              {t("ov.egressMode")}：
              <b className="font-semibold text-ink">{path === "upstream" ? t("ov.upstream") : t("ov.direct")}</b>
            </div>
          </>
        )}
      </div>

      {follow ? (
        <div
          className="mt-2 flex items-center justify-center gap-2 text-[11.5px] text-muted"
          title={follow.detail || undefined}
        >
          <Dot tone={follow.tone} size={6} />
          <span>{follow.text}</span>
        </div>
      ) : null}

      {/* Three addresses, three facts: what the world sees, what China sees, what the NIC has. */}
      <div className="mt-[34px] grid grid-cols-3 gap-6 text-center">
        <Tile
          label={t("ov.exitIp")}
          trailing={
            probe?.proxyCountry ? (
              <CodeTag title={probe.proxyCountry}>{countryTag(probe.proxyCountry)}</CodeTag>
            ) : undefined
          }
          value={proxyValue}
          note={proxyNote}
          title={probe?.detail || probeError || undefined}
        />
        <Tile label={t("ov.directIp")} value={directValue} note={directNote} title={probe?.detail || probeError || undefined} />
        <Tile
          label={t("ov.machineIp")}
          value={egress?.ipv4 || "—"}
          note={egress ? `${egress.name} · /${egress.prefixLen}` : t("ov.noEgress")}
          title={egress ? `${egress.description} · ifIndex ${egress.ifIndex}` : undefined}
        />
      </div>

      {/* Action strip: preset, pause/resume, refresh, self-help. */}
      <div className="mt-[30px] flex flex-wrap items-center justify-center gap-2.5">
        <Segmented
          value={preset}
          options={presetOptions(t)}
          onChange={(next) => actions.onSetPreset(next)}
          disabled={actions.busy !== "" || !actions.ready}
        />
        <GhostButton
          onClick={() => actions.onTogglePause(!paused)}
          disabled={actions.busy !== "" || !actions.ready}
          title={paused ? t("ov.resumeTitle") : t("ov.pauseTitle")}
        >
          {actions.busy === "pause"
            ? t("ov.switching")
            : paused
              ? t("ov.resume")
              : t("ov.pause")}
        </GhostButton>
        <GhostButton onClick={onRefreshProbe} disabled={probing || !actions.ready} title={t("ov.refreshIpTitle")}>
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

      {/* Rate card: current down/up, active count, sparkline, and the three egress facts. */}
      <div className="card mt-[30px]">
        <div className="flex items-baseline gap-4">
          <span className="text-info">↓</span>
          <span className="text-[26px] font-semibold leading-none tabular-nums text-ink">
            {formatRate(rate.down)}
          </span>
          <span className="text-ok">↑</span>
          <span className="text-[15px] font-medium leading-none tabular-nums text-body">
            {formatRate(rate.up)}
          </span>
          <span className="flex-1" />
          <span className="text-[11px] text-faint">
            {standby
              ? t("ov.standbyNoController")
              : connectionsError
                ? t("ov.controllerUnavailable", { error: connectionsError })
                : connections
                  ? t("ov.activeConnections", {
                      n: connections.active,
                      at: formatStamp(connections.checkedAt),
                    })
                  : t("ov.sampling")}
          </span>
        </div>

        <div className="mt-4">
          <Sparkline down={rate.downHistory} up={rate.upHistory} height={46} />
        </div>

        <div className="mt-4 flex flex-col gap-0.5">
          <div className="row">
            <Dot tone={present ? "ok" : "idle"} size={6} />
            <span className="text-[13px]">{t("ov.egressAdapter")}</span>
            <span className="flex-1" />
            <span className="muted font-mono text-[12.5px]">
              {egress?.name || "—"}
              <span className="text-faint">
                · {status?.outboundInterface ? t("ov.pinned") : t("ov.autoDetected")}
              </span>
            </span>
          </div>
          <div className="row">
            <Dot tone="idle" size={6} />
            <span className="text-[13px]">{t("ov.lease")}</span>
            <span className="flex-1" />
            <span className="muted font-mono text-[12.5px]">
              {status ? shortLease(status.leaseId) : "—"}
              {status?.leasePhase ? <Tag tone="ok"> {status.leasePhase}</Tag> : null}
            </span>
          </div>
          <div className="row">
            <Dot tone="idle" size={6} />
            <span className="text-[13px]">{t("ov.path")}</span>
            <span className="flex-1" />
            <span className="muted font-mono text-[12.5px]">
              {status ? `${presetLabel(preset, t)} · ${upstreamLabel(status, config, t)}` : "—"}
            </span>
          </div>
        </div>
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
            <Dot tone={status && tunStartFailed(status) ? "bad" : "warn"} />
          </span>
          <div className="min-w-0">
            <div className="text-[12.5px] leading-5 text-muted">
              {status && tunStartFailed(status)
                ? t("ov.tunStartFailed")
                : status.recoveryBlockedReason || t("ov.recoveryRefused")}
            </div>
            <div className="mt-1 flex items-center gap-2">
              <GhostButton
                onClick={onRecovery}
                disabled={actions.recovering}
                title={t("ov.retryRecoveryTitle")}
              >
                {actions.recovering ? t("app.recoveryBusy") : t("ov.retryRecovery")}
              </GhostButton>
              {recoveryNote ? (
                <span className="text-[11.5px] leading-snug tabular-nums text-faint">{recoveryNote}</span>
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

function Tile({
  label,
  trailing,
  value,
  note,
  title,
}: {
  label: string;
  trailing?: React.ReactNode;
  value: string;
  note: string;
  title?: string;
}) {
  return (
    <div title={title}>
      <div className="flex items-center justify-center gap-1.5 text-[11px] text-muted">
        {label}
        {trailing}
      </div>
      <div className="mt-2 font-mono text-[23px] font-semibold tracking-[-0.01em] tabular-nums text-ink">
        {value}
      </div>
      <div className="mt-1.5 text-[11px] text-faint">{note}</div>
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
    coreKind: "",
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
    audit: {
      state: "",
      phase: "",
      since: "",
      waitingSeconds: 0,
      expired: false,
      patchItem: "",
      patchNote: "",
      message: "",
      last: null,
      knownLeaks: [],
    },
  };
}
