import { useState } from "react";
import { copyText, errorText, probeExitIps, requestPatch, testUpstream } from "../lib/ipc";
import type {
  CheckDto,
  ConfigDto,
  EndpointTestDto,
  ProbeDto,
  SnapshotDto,
} from "../lib/ipc";
import {
  auditStandby,
  checkNextStep,
  compatDomainList,
  formatMillis,
  formatStamp,
  probeTone,
  standbyPatch,
  standbyPatchCannotCarryV6,
  standbyTone,
} from "../lib/derive";
import { useI18n } from "../lib/i18n";
import type { MessageKey, Translate } from "../lib/i18n";
import { openAdapterSettings } from "../lib/win";
import { Dot, GhostButton } from "../components/Primitives";
import { ResolveCheck } from "../components/ResolveCheck";

const LABEL_KEY: Record<string, MessageKey> = {
  service: "ck.label.service",
  controller: "ck.label.controller",
  core: "ck.label.core",
  tun: "ck.label.tun",
  "rival-tun": "ck.label.rival",
  upstream: "ck.label.upstream",
  lease: "ck.label.lease",
  recovery: "ck.label.recovery",
  hotspot: "ck.label.hotspot",
  "agent-compat": "ck.label.agentCompat",
};

/**
 * Localize the static status sentence; machine tails (process image, PID, endpoint, lease phase) come
 * from the machine and are printed as-is.
 */
function detailFor(check: CheckDto, t: Translate): string {
  const raw = check.detail;
  switch (check.id) {
    case "controller":
      return check.state === "ok" ? t("ck.detail.controllerOk") : t("ck.detail.controllerBad");
    case "core":
      return raw === "no core process" ? t("ck.detail.coreNone") : raw;
    case "tun":
      if (raw === "TUN adapter present") return t("ck.detail.tunOk");
      if (raw.startsWith("hotspot compatibility")) return t("ck.detail.tunHotspot");
      if (raw.startsWith("TUN adapter missing: the core answered")) return t("ck.detail.tunStartFailed");
      if (raw === "TUN adapter missing") return t("ck.detail.tunBad");
      return raw;
    case "rival-tun":
      // v5.1: the machine tail is `Meta (ifIndex 32)`; the sentence around it belongs to the UI language.
      if (check.state === "ok") return t("ck.detail.rivalOk");
      if (check.state === "bad") return `${t("ck.detail.rival")} ${raw}`;
      return raw;
    case "upstream":
      return raw === "no active upstream recorded" ? t("ck.detail.upstreamNone") : raw;
    case "recovery":
      // The failed-TUN reason is machine text ("tun-start-failed: …"); say it in the UI's language.
      if (raw.startsWith("tun-start-failed")) return t("ck.detail.tunStartFailed");
      return raw === "not blocked" ? t("ck.detail.recoveryOk") : raw;
    case "hotspot":
      return raw === "off" ? t("ck.detail.hotspotOff") : raw;
    default:
      return raw;
  }
}

interface ActiveLine {
  label: string;
  tone: "ok" | "warn" | "bad" | "idle";
  text: string;
}

interface ActiveResult {
  at: string;
  probe: ProbeDto | null;
  probeError: string;
  endpoint: EndpointTestDto | null;
  endpointError: string;
}

export function Checks({
  checks,
  checksError,
  snapshot,
  config,
  onOpenSettings,
  onRetryRecovery,
  recovering,
  recoveryNote,
}: {
  checks: CheckDto[];
  checksError: string;
  snapshot: SnapshotDto | null;
  config: ConfigDto | null;
  onOpenSettings: () => void;
  /** Re-run recovery once the operator has seen the failed-TUN reason; the service re-heals before starting. */
  onRetryRecovery: () => void;
  /** True while a request is in flight: the button says so and refuses a second click. */
  recovering: boolean;
  /** What the last recovery produced, read back from the snapshot. Rendered here, right under the TUN row. */
  recoveryNote: string;
}) {
  const { t } = useI18n();
  const [active, setActive] = useState<ActiveResult | null>(null);
  const [running, setRunning] = useState(false);
  const [copied, setCopied] = useState(false);
  // T2.1: in standby the TUN row's entry is the audit's patch chain, and a patch changes the machine — it is
  // armed on the first click and applied on the second, so one button still never means two things.
  const [armedPatch, setArmedPatch] = useState("");
  const standby = auditStandby(snapshot?.status ?? null);
  // A v4-only tunnel cannot clear a v6 leak: offering j4.1 for it means "take over, re-check, roll back" — the
  // 2.3.1 field showed exactly that, at the cost of the shared Meta adapter. `config.ipv6` decides.
  const v6Tunnel = config?.ipv6 ?? false;
  const standbyItem = standbyPatch(snapshot?.status?.audit ?? null, v6Tunnel);
  const cannotCarryV6 = standbyPatchCannotCarryV6(snapshot?.status?.audit ?? null, v6Tunnel);

  const applyStandbyPatch = async (item: string) => {
    setArmedPatch("");
    try {
      await requestPatch(item);
    } catch (error) {
      setActive({
        at: formatStamp(new Date().toISOString()),
        probe: null,
        probeError: errorText(error),
        endpoint: null,
        endpointError: "",
      });
    }
  };


  const runActive = async () => {
    setRunning(true);
    const at = formatStamp(new Date().toISOString());
    let probe: ProbeDto | null = null;
    let probeError = "";
    let endpoint: EndpointTestDto | null = null;
    let endpointError = "";
    try {
      probe = await probeExitIps(true);
    } catch (err) {
      probeError = errorText(err);
    }
    try {
      const kind = config?.upstreamKind || "socks5";
      const host = config?.upstreamHost || "127.0.0.1";
      const port = config?.upstreamPort || 11808;
      endpoint = await testUpstream(kind, host, port);
    } catch (err) {
      endpointError = errorText(err);
    }
    setActive({ at, probe, probeError, endpoint, endpointError });
    setRunning(false);
  };

  const copy = async () => {
    const lines = activeLines(active, t);
    if (lines.length === 0) return;
    try {
      await copyText(lines.join("\n"));
      setCopied(true);
      window.setTimeout(() => setCopied(false), 1600);
    } catch {
      setCopied(false);
    }
  };

  return (
    <div className="w-full">


      <section className="atlas-glass mb-4 p-5">
        <div className="mb-3 flex items-end justify-between gap-3">
          <div>
            <div className="text-[15px] font-semibold text-ink">{t("ck.section")}</div>
            <div className="mt-0.5 text-[12px] tabular-nums text-muted">
              {t("ck.healthy", {
                ok: checks.filter((item) => item.state === "ok").length,
                total: checks.length,
              })}
            </div>
          </div>
        </div>
        <div
          className="grid gap-3"
          style={{ gridTemplateColumns: "repeat(auto-fill, minmax(240px, 1fr))" }}
        >
        {checks.map((check) => {
          // T2.2: while the audit stands by, "no controller / no core / no TUN" are what the design says, not
          // faults — the row keeps its place, its detail and its tone only when the machine really failed.
          const tone = standbyTone(check.id, check.state, standby);
          const standbyRow = standby && tone !== check.state;
          // A standby row that the design expects is not a fault, so it gets no advice.
          const nextStep = standbyRow ? "" : checkNextStep(check.id, check.state, t);
          return (
          <div
            key={check.id}
            className={`rounded-[14px] border px-4 py-[14px] ${
              tone === "bad"
                ? "border-[rgba(229,72,77,0.36)] bg-[var(--rose-soft)]"
                : "border-line bg-[var(--row-hover)]"
            }`}
          >
            <div className="flex flex-wrap items-center gap-x-2.5 gap-y-1.5 text-[12.5px]">
              <Dot tone={tone} size={7} />
              <span className="text-[12.5px] font-semibold text-ink">
                {LABEL_KEY[check.id] ? t(LABEL_KEY[check.id]) : check.label}
              </span>
              <span className="min-w-0 flex-1 truncate text-[11.5px] text-muted" title={check.detail}>
                {standbyRow ? t("ck.standbyRow") : detailFor(check, t) || "—"}
              </span>
              {check.id === "agent-compat" && check.state === "warn" ? (
                <GhostButton onClick={onOpenSettings} title={t("set.agentCompat")} className="whitespace-nowrap">
                  {t("set.agentCompatEnable")}
                </GhostButton>
              ) : null}
              {check.id === "tun" && standby ? (
                standbyItem ? (
                  <GhostButton
                    onClick={() => (armedPatch === standbyItem ? void applyStandbyPatch(standbyItem) : setArmedPatch(standbyItem))}
                    title={t("ck.standbyPatchTitle")}
                    className="whitespace-nowrap"
                  >
                    {armedPatch === standbyItem ? t("ck.standbyPatchConfirm") : t("ck.standbyPatch")}
                  </GhostButton>
                ) : cannotCarryV6 ? (
                  // 6.0.3: no dead buttons on this page. A v6 leak that no patch can carry hands over the one
                  // place where it can really be fixed; a report with nothing to patch shows no button at all.
                  <GhostButton
                    onClick={() => void openAdapterSettings()}
                    title={t("ck.standbyV6NoPatchTitle")}
                    className="whitespace-nowrap"
                  >
                    {t("common.openAdapter")}
                  </GhostButton>
                ) : null
              ) : check.id === "tun" && check.state === "bad" ? (
                <GhostButton
                  onClick={onRetryRecovery}
                  disabled={recovering}
                  title={t("ck.repairTunTitle")}
                  className="whitespace-nowrap"
                >
                  {recovering ? t("app.recoveryBusy") : t("ck.repairTun")}
                </GhostButton>
              ) : null}
            </div>
            {check.id === "tun" && recoveryNote ? (
              <div className="pb-1 pl-[18px] text-[11.5px] leading-snug text-muted">{recoveryNote}</div>
            ) : null}
            {check.id === "tun" && standby ? (
              <div className="pb-1 pl-[18px] text-[11px] leading-snug text-faint">
                {standbyItem
                  ? t("ck.standbyPatchHint")
                  : t(cannotCarryV6 ? "ck.standbyV6NoPatchTitle" : "ck.standbyNoPatchTitle")}
              </div>
            ) : null}
            {/* v5.1: a fault is never a dead end — one short next step under the row, same indent as the detail. */}
            {nextStep ? (
              <div className="pb-1 pl-[18px] text-[11px] leading-snug text-faint">{nextStep}</div>
            ) : null}
          </div>
          );
        })}
        {checks.some((item) => item.id === "agent-compat") ? (
          <div className="pl-[18px]">
            <ResolveCheck
              domains={compatDomainList(config?.agentCompatDomains)}
              onOpenSettings={onOpenSettings}
              showEnable={false}
            />
          </div>
        ) : null}
        {checks.length === 0 ? (
          <div className="px-2 py-3 text-[12px] text-faint">{checksError || t("ck.none")}</div>
        ) : null}
        </div>
      </section>

      <section className="atlas-glass mb-4 p-5">
        <div className="flex flex-wrap items-center gap-1 whitespace-nowrap">
        <GhostButton onClick={() => void runActive()} disabled={running} title={t("ck.runTitle")}>
          {running ? t("ck.running") : t("ck.runActive")}
        </GhostButton>
        <GhostButton
          onClick={() => void copy()}
          disabled={activeLines(active, t).length === 0}
          title={t("ck.copyTitle")}
        >
          {copied ? t("common.copied") : t("ck.copy")}
        </GhostButton>
        <span className="ml-1 truncate text-[11px] text-faint" title={snapshot?.root ?? ""}>
          {snapshot?.root ?? ""}
        </span>
        </div>
      </section>

      {active ? (
        <section className="atlas-glass mb-4 p-5">
          <div className="mb-1 flex items-center gap-2 px-2 text-[11px] tabular-nums text-faint">
            <span>{active.at}</span>
            <span>{t("ck.active")}</span>
          </div>
          {([
            {
              label: t("ck.exitIp"),
              tone: active.probe ? probeTone(active.probe.state) : "bad",
              text: active.probeError
                ? active.probeError
                : active.probe
                  ? `${active.probe.proxyIp || "—"} ${active.probe.proxyCountry}${active.probe.cached ? t("ck.cached") : ""}`
                  : "—",
            },
            {
              label: t("ck.directIp"),
              tone: active.probe ? probeTone(active.probe.state) : "bad",
              text: active.probeError
                ? active.probeError
                : active.probe
                  ? active.probe.directIp || "—"
                  : "—",
            },
            {
              label: t("ck.upstreamLatency"),
              tone: active.endpoint ? (active.endpoint.ok ? "ok" : "bad") : "bad",
              text: active.endpointError
                ? active.endpointError
                : active.endpoint
                  ? `${formatMillis(active.endpoint.millis)} · ${active.endpoint.detail}`
                  : "—",
            },
          ] satisfies ActiveLine[]).map((line) => (
            <div key={line.label} className="flex items-center gap-3 px-2 py-1 text-[12.5px]">
              <Dot tone={line.tone} size={6} />
              <span className="w-[92px] shrink-0 text-ink">{line.label}</span>
              <span className="truncate tabular-nums text-muted" title={line.text}>
                {line.text}
              </span>
            </div>
          ))}
        </section>
      ) : null}


    </div>
  );
}

/** The clipboard text of an active check: one fact per line, no decoration. */
function activeLines(result: ActiveResult | null, t: Translate): string[] {
  if (!result) return [];
  const lines: string[] = [t("ck.clipHeader", { at: result.at })];
  if (result.probeError) {
    lines.push(t("ck.clipLine", { label: t("ck.exitIp"), text: result.probeError }));
  } else if (result.probe) {
    lines.push(
      t("ck.clipLine", {
        label: t("ov.exitIp"),
        text: `${result.probe.proxyIp || "—"} ${result.probe.proxyCountry || ""} ${
          result.probe.cached ? t("ov.cached") : ""
        }`.trim(),
      }),
    );
    lines.push(t("ck.clipLine", { label: t("ov.directIp"), text: result.probe.directIp || "—" }));
  }
  if (result.endpointError) {
    lines.push(t("ck.clipLine", { label: t("ck.upstreamLatency"), text: result.endpointError }));
  } else if (result.endpoint) {
    lines.push(
      t("ck.clipLine", {
        label: t("ck.upstreamLatency"),
        text: `${formatMillis(result.endpoint.millis)} · ${result.endpoint.detail}`,
      }),
    );
  }
  return lines;
}
