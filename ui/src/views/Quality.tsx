import type { QualityDto } from "../lib/ipc";
import { SeriesChart } from "../components/Primitives";

/**
 * The 24 h quality page. Every number here comes from the window's own sampler, so the honest edges
 * are stated rather than smoothed over: no samples while the window was closed, and a grey slot means
 * "no data", never "healthy".
 */
export function Quality({ data, error }: { data: QualityDto | null; error: string }) {
  const points = data?.points ?? [];
  const series = points.map((point) => ({
    value: point.latencyMs,
    present: point.state !== "down",
  }));

  return (
    <div className="max-w-[860px]">
      <div className="grid grid-cols-4 gap-6">
        <Key label="Uptime" value={data ? `${data.onlinePct.toFixed(1)}%` : "—"} note="controller reachable and the lease is ACTIVE" />
        <Key
          label="Average latency"
          value={data && data.samples > 0 ? `${data.avgLatencyMs} ms` : "—"}
          note={`round-trip time · over ${data?.degradedMs ?? 300}ms counts as degraded`}
        />
        <Key
          label="Outages"
          value={data ? String(data.interruptions) : "—"}
          note="consecutive failures count once"
          tone={data && data.interruptions > 0 ? "warn" : "plain"}
        />
        <Key
          label="Proxy share"
          value={data ? `${data.proxyPct}%` : "—"}
          note="share of active connections going through the proxy"
        />
      </div>

      <div className="mt-8">
        <div className="flex items-baseline justify-between">
          <div className="text-[11px] tracking-[0.04em] text-muted">24-hour status · one cell per 15 minutes</div>
          <div className="text-[11px] tabular-nums text-faint">
            {data ? `${data.samples} samples · every ${data.sampleSeconds}s` : ""}
          </div>
        </div>
        <Bar slots={data?.bar ?? []} />
        <div className="mt-2 flex items-center gap-4 text-[10.5px] text-faint">
          <Legend color="#10B981" label="Healthy" />
          <Legend color="#F59E0B" label="Degraded" />
          <Legend color="#F43F5E" label="Down" />
          <Legend color="#E5E7EB" label="No data" />
          <span className="ml-auto tabular-nums">
            {data?.since ? `since ${data.since}` : "no samples yet"}
          </span>
        </div>
      </div>

      <div className="mt-8">
        <div className="flex items-baseline justify-between">
          <div className="text-[11px] tracking-[0.04em] text-muted">Latency</div>
          <div className="text-[11px] tabular-nums text-faint">
            {data && data.avgLatencyMs > 0 ? `avg ${data.avgLatencyMs} ms` : ""}
          </div>
        </div>
        <div className="mt-2">
          {series.length >= 2 ? (
            <SeriesChart series={series} height={92} />
          ) : (
            <div className="py-6 text-[12px] text-faint">Fewer than two samples, so no line yet.</div>
          )}
        </div>
        <div className="mt-1 text-[11px] leading-5 text-faint">{data?.note ?? ""}</div>
      </div>

      <div className="mt-8">
        <div className="flex items-baseline justify-between">
          <div className="text-[11px] tracking-[0.04em] text-muted">Incidents</div>
          <div className="text-[11px] tabular-nums text-faint">{data?.events.length ?? 0} events</div>
        </div>
        <div className="mt-1 grid grid-cols-[1fr_88px_1fr] gap-3 border-b border-line px-2 pb-2 text-[11px] tracking-[0.04em] text-faint">
          <span>Start</span>
          <span className="text-right">Duration</span>
          <span>Reason</span>
        </div>
        <div className="max-h-[30vh] overflow-y-auto">
          {(data?.events ?? []).map((event, index) => (
            <div
              key={`${event.start}:${index}`}
              className="reveal grid grid-cols-[1fr_88px_1fr] items-center gap-3 px-2 py-1.5 text-[12.5px]"
            >
              <span className="truncate tabular-nums text-ink">{event.start}</span>
              <span className="text-right tabular-nums text-body">{formatSeconds(event.seconds)}</span>
              <span className="truncate text-[11.5px] text-muted" title={event.reason}>
                {event.reason || "no reply"}
              </span>
            </div>
          ))}
          {(data?.events.length ?? 0) === 0 ? (
            <div className="px-2 py-3 text-[12px] text-faint">
              {error ? error : "no outages recorded in this window."}
            </div>
          ) : null}
        </div>
      </div>

      <div className="mt-8 border-t border-line pt-3 text-[11px] tabular-nums text-faint">
        {data
          ? `Sample files ${data.files} / ${data.maxFiles} · ${data.metricsDir}`
          : error
            ? error
            : ""}
      </div>
    </div>
  );
}

function Key({
  label,
  value,
  note,
  tone = "plain",
}: {
  label: string;
  value: string;
  note: string;
  tone?: "plain" | "warn";
}) {
  return (
    <div className="min-w-0">
      <div className="mb-2 text-[11px] tracking-[0.04em] text-muted">{label}</div>
      <div
        className={`truncate text-[23px] font-semibold leading-none tracking-[-0.01em] tabular-nums ${
          tone === "warn" ? "text-ink" : "text-ink"
        }`}
      >
        {value}
      </div>
      <div className="mt-1.5 truncate text-[11.5px] text-faint" title={note}>
        {note}
      </div>
    </div>
  );
}

function Bar({ slots }: { slots: string[] }) {
  const list = slots.length > 0 ? slots : Array.from({ length: 24 }, () => "none");
  return (
    <div className="mt-2 flex h-2.5 w-full items-stretch overflow-hidden rounded-[2px]">
      {list.map((slot, index) => (
        <span
          key={index}
          className="flex-1"
          style={{ background: colorOf(slot) }}
          title={`${slotLabel(slot)} · segment ${index + 1} / ${list.length}`}
        />
      ))}
    </div>
  );
}

function colorOf(slot: string): string {
  switch (slot) {
    case "ok":
      return "#10B981";
    case "degraded":
      return "#F59E0B";
    case "down":
      return "#F43F5E";
    default:
      return "#E5E7EB";
  }
}

function slotLabel(slot: string): string {
  switch (slot) {
    case "ok":
      return "healthy";
    case "degraded":
      return "degraded";
    case "down":
      return "down";
    default:
      return "no data";
  }
}

function Legend({ color, label }: { color: string; label: string }) {
  return (
    <span className="inline-flex items-center gap-1.5">
      <span className="h-2 w-2 rounded-[2px]" style={{ background: color }} />
      {label}
    </span>
  );
}

function formatSeconds(seconds: number): string {
  if (seconds < 60) return `${seconds}s`;
  const minutes = Math.floor(seconds / 60);
  const rest = seconds % 60;
  if (minutes < 60) return rest === 0 ? `${minutes}m` : `${minutes}m${rest}s`;
  const hours = Math.floor(minutes / 60);
  return `${hours}h${minutes % 60}m`;
}
