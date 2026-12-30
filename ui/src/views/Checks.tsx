import { useCallback, useEffect, useState } from "react";
import { copyText, errorText, probeExitIps, readLogTail, requestAudit, requestPatch, testUpstream } from "../lib/ipc";
import type {
  CheckDto,
  ConfigDto,
  DiagDto,
  EndpointTestDto,
  LogTailDto,
  ProbeDto,
  SnapshotDto,
} from "../lib/ipc";
import {
  auditStandby,
  checkNextStep,
  compatDomainList,
  formatMillis,
  formatStamp,
  logLabel,
  probeTone,
  standbyPatch,
  standbyPatchCannotCarryV6,
  standbyTone,
} from "../lib/derive";
import { useI18n } from "../lib/i18n";
import type { MessageKey, Translate } from "../lib/i18n";
import { Dot, GhostButton, SectionLabel } from "../components/Primitives";
import { AuditPanel } from "../components/AuditPanel";
import { ResolveCheck } from "../components/ResolveCheck";

const logNames = ["watcher.log", "guard.log", "upstream-switch.log"];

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
  onExport,
  exporting,
  diag,
  diagError,
  onOpenRoot,
  onOpenSettings,
  onRetryRecovery,
  recovering,
  recoveryNote,
  /** G5: when shown as the diagnostics subpage, the audit table stays in 检查表 (one truth). */
  diagnostics = false,
  onOpenChecklist,
}: {
  checks: CheckDto[];
  checksError: string;
  snapshot: SnapshotDto | null;
  config: ConfigDto | null;
  onExport: () => void;
  exporting: boolean;
  diag: DiagDto | null;
  diagError: string;
  onOpenRoot: () => void;
  onOpenSettings: () => void;
  /** Re-run recovery once the operator has seen the failed-TUN reason; the service re-heals before starting. */
  onRetryRecovery: () => void;
  /** True while a request is in flight: the button says so and refuses a second click. */
  recovering: boolean;
  /** What the last recovery produced, read back from the snapshot. Rendered here, right under the TUN row. */
  recoveryNote: string;
  diagnostics?: boolean;
  onOpenChecklist?: () => void;
}) {
  const { t } = useI18n();
  const [active, setActive] = useState<ActiveResult | null>(null);
  const [running, setRunning] = useState(false);
  const [copied, setCopied] = useState(false);
  const [auditBusy, setAuditBusy] = useState(false);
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

  // A manual check is only a request: the service owns the probes, so the window just asks and waits for the
  // next snapshot. Errors are shown as-is — a refused request must not look like a quiet success.
  const runAudit = async () => {
    setAuditBusy(true);
    try {
      await requestAudit();
    } catch (error) {
      setActive({
        at: formatStamp(new Date().toISOString()),
        probe: null,
        probeError: errorText(error),
        endpoint: null,
        endpointError: "",
      });
    } finally {
      setAuditBusy(false);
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
    <div className="mx-auto max-w-[920px]">
      {/* G5: the old check area is a diagnostics subpage and does not compete with 检查表 for the truth. */}
      {diagnostics ? (
        <section className="card mb-5">
          <div className="flex flex-wrap items-center gap-2 px-2 py-2">
            <span className="text-[12px] text-muted">{t("zone.diagnostics")} · {t("zone.checklist.projection")}</span>
            <GhostButton onClick={() => onOpenChecklist?.()}>{t("zone.nav.checklist")}</GhostButton>
          </div>
        </section>
      ) : (
        <AuditPanel
          audit={snapshot?.status?.audit ?? null}
          onRun={() => void runAudit()}
          running={auditBusy}
        />
      )}

      <section className="card mb-5">
        <div className="flex items-baseline justify-between">
          <SectionLabel>{t("ck.section")}</SectionLabel>
          <span className="text-[11px] tabular-nums text-faint">
            {t("ck.healthy", {
              ok: checks.filter((item) => item.state === "ok").length,
              total: checks.length,
            })}
          </span>
        </div>
        <div className="mt-1">
        {checks.map((check) => {
          // T2.2: while the audit stands by, "no controller / no core / no TUN" are what the design says, not
          // faults — the row keeps its place, its detail and its tone only when the machine really failed.
          const tone = standbyTone(check.id, check.state, standby);
          const standbyRow = standby && tone !== check.state;
          // A standby row that the design expects is not a fault, so it gets no advice.
          const nextStep = standbyRow ? "" : checkNextStep(check.id, check.state, t);
          return (
          <div key={check.id}>
            <div className="reveal flex items-center gap-3 px-2 py-1.5 text-[12.5px]">
              <Dot tone={tone} size={6} />
              <span className="w-[92px] shrink-0 text-ink">
                {LABEL_KEY[check.id] ? t(LABEL_KEY[check.id]) : check.label}
              </span>
              <span className="truncate text-muted" title={check.detail}>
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
                ) : (
                  <GhostButton
                    onClick={() => undefined}
                    disabled
                    title={t(cannotCarryV6 ? "ck.standbyV6NoPatchTitle" : "ck.standbyNoPatchTitle")}
                    className="whitespace-nowrap"
                  >
                    {t(cannotCarryV6 ? "ck.standbyV6NoPatch" : "ck.standbyNoPatch")}
                  </GhostButton>
                )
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
              <div className="pb-1.5 pl-[108px] text-[11.5px] leading-snug text-muted">{recoveryNote}</div>
            ) : null}
            {check.id === "tun" && standby ? (
              <div className="pb-1.5 pl-[108px] text-[11px] leading-snug text-faint">
                {standbyItem
                  ? t("ck.standbyPatchHint")
                  : t(cannotCarryV6 ? "ck.standbyV6NoPatchTitle" : "ck.standbyNoPatchTitle")}
              </div>
            ) : null}
            {/* v5.1: a fault is never a dead end — one short next step under the row, same indent as the detail. */}
            {nextStep ? (
              <div className="pb-1.5 pl-[108px] text-[11px] leading-snug text-faint">{nextStep}</div>
            ) : null}
          </div>
          );
        })}
        {checks.some((item) => item.id === "agent-compat") ? (
          <div className="pl-[108px]">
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

      <section className="card mb-5">
        <div className="flex flex-wrap items-center gap-1 whitespace-nowrap">
        <GhostButton onClick={onExport} disabled={exporting} title={t("ck.exportTitle")}>
          {exporting ? t("ck.exporting") : t("ck.export")}
        </GhostButton>
        <GhostButton onClick={onOpenRoot} title={t("ck.openRootTitle")}>
          {t("ck.openRoot")}
        </GhostButton>
        <span className="mx-1 text-[11px] text-faint">|</span>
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
        <section className="card mb-5">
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

      {diag ? (
        <section className="card mb-5">
          <div className="break-all font-mono text-[11.5px] leading-5 text-muted">
            {diag.dryRun ? t("ck.dryRun") : diag.path || "—"}
          </div>
          <div className="mt-1 text-[11.5px] tabular-nums text-faint">
            {t("ck.diagFiles", {
              files: diag.files,
              absent: diag.absent,
              secrets: diag.secrets,
              ips: diag.ips,
              paths: diag.maskedPaths,
            })}
          </div>
        </section>
      ) : null}
      {diagError ? <div className="mb-3 px-2 text-[11.5px] text-bad">{diagError}</div> : null}

      <LogTail />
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

function LogTail() {
  const { t } = useI18n();
  const [open, setOpen] = useState(false);
  const [name, setName] = useState(logNames[0]);
  const [tail, setTail] = useState<LogTailDto | null>(null);
  const [error, setError] = useState("");

  const load = useCallback(async (which: string) => {
    try {
      setTail(await readLogTail(which, 20));
      setError("");
    } catch (err) {
      setError(errorText(err));
    }
  }, []);

  useEffect(() => {
    if (open) void load(name);
  }, [open, name, load]);

  return (
    <section className="card mt-5">
      <div className="flex items-center gap-1">
        <button
          type="button"
          onClick={() => setOpen((value) => !value)}
          className="reveal inline-flex h-8 items-center gap-2 px-2.5 text-[12px] text-muted hover:text-ink"
        >
          <svg width="10" height="10" viewBox="0 0 10 10" fill="none" aria-hidden>
            <path
              d={open ? "M2 4l3 3 3-3" : "M4 2l3 3-3 3"}
              stroke="currentColor"
              strokeWidth="1.2"
              strokeLinecap="round"
              strokeLinejoin="round"
            />
          </svg>
          {t("ck.logTail")}
        </button>
        {open
          ? logNames.map((item) => (
              <button
                key={item}
                type="button"
                onClick={() => setName(item)}
                className={[
                  "reveal inline-flex h-7 items-center px-2 text-[11.5px] transition-colors duration-150",
                  item === name ? "bg-hover text-ink" : "text-faint hover:text-muted",
                ].join(" ")}
              >
                {logLabel(item, t)}
              </button>
            ))
          : null}
        {open && tail ? (
          <span className="ml-1 text-[11px] tabular-nums text-faint">
            {t("ck.logLines", { n: tail.lines.length, total: tail.totalLines })}
          </span>
        ) : null}
      </div>

      {open ? (
        <div className="mt-2 max-h-[220px] select-text overflow-auto px-2">
          {tail && tail.lines.length > 0 ? (
            <pre className="whitespace-pre-wrap break-words font-mono text-[11px] leading-[18px] text-muted">
              {tail.lines.join("\n")}
            </pre>
          ) : (
            <div className="py-2 text-[11.5px] text-faint">{tail?.error || error || t("ck.empty")}</div>
          )}
        </div>
      ) : null}
    </section>
  );
}
