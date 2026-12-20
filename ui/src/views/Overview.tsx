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
  formatRate,
  formatStamp,
  headline,
  hotspotEndpoint,
  presetLabel,
  presets,
  probeTone,
  shortLease,
  upstreamLabel,
} from "../lib/derive";
import { useRate } from "../lib/useRate";
import { Dot, CodeTag, GhostButton, Metric, Segmented, Sparkline, Tag } from "../components/Primitives";
import type { Feedback } from "../App";

interface Actions {
  feedback: Feedback | null;
  busy: string;
  onSetPreset: (preset: string) => void;
  onTogglePause: (paused: boolean) => void;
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
  const [copied, setCopied] = useState(false);
  const status = snapshot?.status;
  const present = snapshot?.statusPresent ?? false;
  const head = headline({ present, status: status ?? emptyStatus() });
  const egress = status ? egressAdapter(adapters, status) : null;
  const endpoint = status ? hotspotEndpoint(status, config?.hotspotProxyPort ?? 8899) : "";
  const rate = useRate(connections);
  const preset = config?.rulesPreset || status?.preset || "";
  const paused = config ? !config.tunEnabled : false;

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
      <div className="flex items-center gap-2">
        <Dot tone={head.tone} />
        <span className="text-[13px] text-ink">{head.text}</span>
        <span className="text-[11.5px] tabular-nums text-faint">{formatStamp(status?.time ?? "")}</span>
      </div>

      {/*
        Three addresses, three different facts: what the world sees, what China sees, what the NIC has.
        This is the one grouped surface in the window — a single #F9FAFB panel, no border, no shadow —
        because these three numbers are the whole point of the page.
      */}
      <div className="mt-8 rounded-xl bg-panel px-6 py-5">
        <div className="grid grid-cols-3 gap-6">
          <Metric
            label="Exit IP (proxy)"
            value={probeValue(probe, probing, probeError, "proxy")}
            note={probeNote(probe, probing, probeError, "proxy")}
            title={probe?.detail || probeError || undefined}
            labelTrailing={
              probe?.proxyCountry ? (
                <CodeTag title={probe.proxyCountry}>{countryTag(probe.proxyCountry)}</CodeTag>
              ) : undefined
            }
          />
          <Metric
            label="Direct IP (local)"
            value={probeValue(probe, probing, probeError, "direct")}
            note={probeNote(probe, probing, probeError, "direct")}
            title={probe?.detail || probeError || undefined}
          />
          <Metric
            label="This machine IP"
            level="secondary"
            value={egress?.ipv4 || "—"}
            note={egress ? `${egress.name} · /${egress.prefixLen}` : "no outbound adapter identified"}
            title={egress ? `${egress.description} · ifIndex ${egress.ifIndex}` : undefined}
          />
        </div>
      </div>

      <div className="mt-8 grid grid-cols-3 gap-6">
        <Metric
          label="Outbound adapter"
          level="secondary"
          value={egress?.name || "—"}
          note={status?.outboundInterface ? "pinned" : "auto-detected"}
        />
        <Metric
          label="Lease"
          level="secondary"
          value={status ? shortLease(status.leaseId) : "—"}
          note={status?.leasePhase ? status.leasePhase : "no lease"}
          title={status?.leaseId ? `full lease ${status.leaseId}` : undefined}
        />
        <Metric
          label="Path"
          level="secondary"
          value={status?.upstream ? "upstream" : "direct"}
          note={status ? `${presetLabel(preset)} · ${upstreamLabel(status)}` : "—"}
          title={status?.preset ? `preset ${status.preset}` : undefined}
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
              ? `controller unavailable · ${connectionsError}`
              : connections
                ? `active connections ${connections.active} · ${formatStamp(connections.checkedAt)}`
                : "sampling"}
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
          options={presets}
          onChange={(next) => actions.onSetPreset(next)}
          disabled={actions.busy !== ""}
        />
        <span className="text-[11px] text-line">|</span>
        <GhostButton
          onClick={() => actions.onTogglePause(!paused)}
          disabled={actions.busy !== ""}
          title={paused ? "Resume TUN takeover (PATCH tun.enable and verify)" : "Pause TUN takeover (PATCH tun.enable and verify)"}
        >
          {actions.busy === "pause" ? "switching…" : paused ? "Resume takeover" : "Pause takeover"}
        </GhostButton>
        <GhostButton
          onClick={onRefreshProbe}
          disabled={probing}
          title="Drop the failure cache and re-probe the exit / direct IP"
        >
          {probing ? "probing…" : "Refresh IP"}
        </GhostButton>
        {paused ? <Tag tone="warn">Paused</Tag> : null}
      </div>

      {actions.feedback ? (
        <div className="mt-4 flex items-start gap-2">
          <span className="mt-[5px]">
            <Dot tone={actions.feedback.tone} size={6} />
          </span>
          <span className="text-[11.5px] leading-5 text-muted">{actions.feedback.text}</span>
        </div>
      ) : null}

      {endpoint ? (
        <button
          type="button"
          onClick={() => void copy()}
          className="reveal mt-6 inline-flex h-8 items-center gap-2 px-2.5 text-[12.5px] tabular-nums text-muted hover:text-ink"
          title="Click to copy the hotspot proxy address"
        >
          <Dot tone="warn" size={6} />
          <span>{endpoint}</span>
          <span className="text-[11px] text-faint">{copied ? "copied" : "hotspot compatible · phone can connect"}</span>
        </button>
      ) : null}

      {status?.recoveryBlocked ? (
        <div className="mt-6 flex items-start gap-3">
          <span className="mt-[5px]">
            <Dot tone="warn" />
          </span>
          <div className="min-w-0">
            <div className="text-[12.5px] leading-5 text-muted">
              {status.recoveryBlockedReason || "recovery was refused"}
            </div>
            <div className="mt-1 flex items-center gap-2">
              <GhostButton onClick={onRecovery} title="Write a recovery request for the service to consume">
                Retry recovery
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
): string {
  if (probing && !probe) return "probing…";
  if (!probe) return probeError ? "unreachable" : "—";
  const ip = side === "proxy" ? probe.proxyIp : probe.directIp;
  return ip || "unreachable";
}

/** The note under a probed address: only the side that actually answered gets a clean sentence. */
function probeNote(
  probe: ProbeDto | null,
  probing: boolean,
  probeError: string,
  side: "proxy" | "direct",
): string {
  if (probing && !probe) return "probing…";
  if (!probe) {
    return probeError ? `probe failed · ${probeError}` : "not probed";
  }
  const ip = side === "proxy" ? probe.proxyIp : probe.directIp;
  if (!ip) {
    // Prefer the side's own reason (a timeout on one route, a dead controller on the other) and fall back to
    // the aggregate detail so a failure is never mute.
    const reason = (side === "proxy" ? probe.proxyError : probe.directError) || probe.detail;
    return reason ? `probe failed · ${reason}` : "probe failed · no reply";
  }
  // The OS default route is the TUN here, so the "direct" path is captured by it and exits through the
  // proxy. Saying so is better than showing two identical addresses with no explanation.
  if (side === "direct" && probe.proxyIp.length > 0 && probe.proxyIp === probe.directIp) {
    return "same as the exit · direct traffic captured by the TUN";
  }
  const when = probe.cached ? "cached" : formatStamp(probe.checkedAt);
  return `${when} · ${probeTone(probe.state) === "ok" ? "answered" : "partially answered"}`;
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
  };
}
