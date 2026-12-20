import { useCallback, useEffect, useState } from "react";
import { copyText, errorText, probeExitIps, readLogTail, testUpstream } from "../lib/ipc";
import type {
  CheckDto,
  ConfigDto,
  DiagDto,
  EndpointTestDto,
  LogTailDto,
  ProbeDto,
  SnapshotDto,
} from "../lib/ipc";
import { formatMillis, formatStamp, logLabels, probeTone } from "../lib/derive";
import { Dot, GhostButton, SectionLabel } from "../components/Primitives";

const logNames = ["watcher.log", "guard.log", "upstream-switch.log"];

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
}) {
  const [active, setActive] = useState<ActiveResult | null>(null);
  const [running, setRunning] = useState(false);
  const [copied, setCopied] = useState(false);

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
    const lines = activeLines(active);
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
    <div className="max-w-[760px]">
      <div className="flex items-baseline justify-between">
        <SectionLabel>Checks</SectionLabel>
        <span className="text-[11px] tabular-nums text-faint">
          {checks.filter((item) => item.state === "ok").length} / {checks.length} healthy
        </span>
      </div>
      <div className="mt-1">
        {checks.map((check) => (
          <div key={check.id} className="reveal flex items-center gap-3 px-2 py-1.5 text-[12.5px]">
            <Dot tone={check.state} size={6} />
            <span className="w-[92px] shrink-0 text-ink">{check.label}</span>
            <span className="truncate text-muted" title={check.detail}>
              {check.detail || "—"}
            </span>
          </div>
        ))}
        {checks.length === 0 ? (
          <div className="px-2 py-3 text-[12px] text-faint">{checksError || "no check results yet"}</div>
        ) : null}
      </div>

      <div className="mt-9 flex items-center gap-1">
        <GhostButton onClick={onExport} disabled={exporting} title="Write a redacted diagnostic bundle to the desktop">
          {exporting ? "exporting…" : "Export redacted bundle"}
        </GhostButton>
        <GhostButton onClick={onOpenRoot} title="Open the root folder in Explorer">
          Open root folder
        </GhostButton>
        <span className="mx-1 text-[11px] text-faint">|</span>
        <GhostButton onClick={() => void runActive()} disabled={running} title="Probe the proxy exit IP, direct IP and upstream latency in parallel">
          {running ? "checking…" : "Run active checks"}
        </GhostButton>
        <GhostButton onClick={() => void copy()} disabled={activeLines(active).length === 0} title="Copy the results as text">
          {copied ? "copied" : "Copy results"}
        </GhostButton>
        <span className="ml-1 truncate text-[11px] text-faint" title={snapshot?.root ?? ""}>
          {snapshot?.root ?? ""}
        </span>
      </div>

      {active ? (
        <div className="mt-3">
          <div className="mb-1 flex items-center gap-2 px-2 text-[11px] tabular-nums text-faint">
            <span>{active.at}</span>
            <span>Active checks</span>
          </div>
          {([
            {
              label: "Exit IP",
              tone: active.probe ? probeTone(active.probe.state) : "bad",
              text: active.probeError
                ? active.probeError
                : active.probe
                  ? `${active.probe.proxyIp || "—"} ${active.probe.proxyCountry}${active.probe.cached ? " · cached" : ""}`
                  : "—",
            },
            {
              label: "Direct IP",
              tone: active.probe ? probeTone(active.probe.state) : "bad",
              text: active.probeError
                ? active.probeError
                : active.probe
                  ? active.probe.directIp || "—"
                  : "—",
            },
            {
              label: "Upstream latency",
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
        </div>
      ) : null}

      {diag ? (
        <div className="mt-4 px-2">
          <div className="break-all font-mono text-[11.5px] leading-5 text-muted">
            {diag.dryRun ? "dry run: nothing written" : diag.path || "—"}
          </div>
          <div className="mt-1 text-[11.5px] tabular-nums text-faint">
            Files {diag.files} · missing {diag.absent} · redacted secrets {diag.secrets} / IPs {diag.ips} / paths{" "}
            {diag.maskedPaths}
          </div>
        </div>
      ) : null}
      {diagError ? <div className="mt-3 px-2 text-[11.5px] text-bad">{diagError}</div> : null}

      <LogTail />
    </div>
  );
}

/** The clipboard text of an active check: one fact per line, no decoration. */
function activeLines(result: ActiveResult | null): string[] {
  if (!result) return [];
  const lines: string[] = [`LocalEgress active checks ${result.at}`];
  if (result.probeError) {
    lines.push(`Exit IP: ${result.probeError}`);
  } else if (result.probe) {
    lines.push(
      `Exit IP (proxy): ${result.probe.proxyIp || "—"} ${result.probe.proxyCountry || ""} ${result.probe.cached ? "cached" : ""}`.trim(),
    );
    lines.push(`Direct IP (local): ${result.probe.directIp || "—"}`);
  }
  if (result.endpointError) {
    lines.push(`Upstream latency: ${result.endpointError}`);
  } else if (result.endpoint) {
    lines.push(`Upstream latency: ${formatMillis(result.endpoint.millis)} · ${result.endpoint.detail}`);
  }
  return lines;
}

function LogTail() {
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
    <div className="mt-10">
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
          Log tail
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
                {logLabels[item] ?? item}
              </button>
            ))
          : null}
        {open && tail ? (
          <span className="ml-1 text-[11px] tabular-nums text-faint">
            Last {tail.lines.length} / {tail.totalLines} lines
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
            <div className="py-2 text-[11.5px] text-faint">{tail?.error || error || "empty"}</div>
          )}
        </div>
      ) : null}
    </div>
  );
}
