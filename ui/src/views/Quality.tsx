import type { QualityDto } from "../lib/ipc";
import { SeriesChart } from "../components/Primitives";
import { useI18n } from "../lib/i18n";
import type { Translate } from "../lib/i18n";

/**
 * The 24 h quality page. Every number here comes from the window's own sampler, so the honest edges
 * are stated rather than smoothed over: no samples while the window was closed, and a grey slot means
 * "no data", never "healthy".
 */
export function Quality({ data, error }: { data: QualityDto | null; error: string }) {
  const { t } = useI18n();
  const points = data?.points ?? [];
  const series = points.map((point) => ({
    value: point.latencyMs,
    present: point.state !== "down",
  }));

  return (
    <div className="mx-auto max-w-[920px]">
      <section className="card mb-5">
        <div className="grid grid-cols-2 gap-6 sm:grid-cols-4">
          <Key label={t("q.uptime")} value={data ? `${data.onlinePct.toFixed(1)}%` : "—"} note={t("q.uptimeNote")} />
          <Key
            label={t("q.avgLatency")}
            value={data && data.samples > 0 ? `${data.avgLatencyMs} ms` : "—"}
            note={t("q.avgLatencyNote", { n: data?.degradedMs ?? 300 })}
          />
          <Key
            label={t("q.outages")}
            value={data ? String(data.interruptions) : "—"}
            note={t("q.outagesNote")}
            tone={data && data.interruptions > 0 ? "warn" : "plain"}
          />
          <Key
            label={t("q.proxyShare")}
            value={data ? `${data.proxyPct}%` : "—"}
            note={t("q.proxyShareNote")}
          />
        </div>
      </section>

      <section className="card mb-5">
        <div className="flex items-baseline justify-between">
          <div className="text-[11px] tracking-[0.04em] text-muted">{t("q.bar")}</div>
          <div className="text-[11px] tabular-nums text-faint">
            {data ? t("q.samples", { n: data.samples, s: data.sampleSeconds }) : ""}
          </div>
        </div>
        <Bar slots={data?.bar ?? []} />
        <div className="mt-2 flex items-center gap-4 text-[10.5px] text-faint">
          <Legend color="#10B981" label={t("q.legendHealthy")} />
          <Legend color="#F59E0B" label={t("q.legendDegraded")} />
          <Legend color="#F43F5E" label={t("q.legendDown")} />
          <Legend color="var(--stroke)" label={t("q.legendNone")} />
          <span className="ml-auto tabular-nums">
            {data?.since ? t("q.since", { at: data.since }) : t("q.noSamples")}
          </span>
        </div>
      </section>

      <section className="card mb-5">
        <div className="flex items-baseline justify-between">
          <div className="text-[11px] tracking-[0.04em] text-muted">{t("q.latency")}</div>
          <div className="text-[11px] tabular-nums text-faint">
            {data && data.avgLatencyMs > 0 ? t("q.avg", { n: data.avgLatencyMs }) : ""}
          </div>
        </div>
        <div className="mt-2">
          {series.length >= 2 ? (
            <SeriesChart series={series} height={92} />
          ) : (
            <div className="py-6 text-[12px] text-faint">{t("q.fewSamples")}</div>
          )}
        </div>
        <div className="mt-1 text-[11px] leading-5 text-faint">
          {data ? t("q.note", { s: data.sampleSeconds }) : ""}
        </div>
      </section>

      <section className="card">
        <div className="flex items-baseline justify-between">
          <div className="text-[11px] tracking-[0.04em] text-muted">{t("q.incidents")}</div>
          <div className="text-[11px] tabular-nums text-faint">
            {t("q.events", { n: data?.events.length ?? 0 })}
          </div>
        </div>
        <div className="mt-1 grid grid-cols-[1fr_88px_1fr] gap-3 border-b border-line px-2 pb-2 text-[11px] tracking-[0.04em] text-faint">
          <span>{t("q.colStart")}</span>
          <span className="text-right">{t("q.colDuration")}</span>
          <span>{t("q.colReason")}</span>
        </div>
        <div className="max-h-[30vh] overflow-y-auto">
          {(data?.events ?? []).map((event, index) => (
            <div
              key={`${event.start}:${index}`}
              className="reveal grid grid-cols-[1fr_88px_1fr] items-center gap-3 px-2 py-1.5 text-[12.5px]"
            >
              <span className="truncate tabular-nums text-ink">{event.start}</span>
              <span className="text-right tabular-nums text-body">{formatSeconds(event.seconds)}</span>
              <span className="break-words text-[11.5px] text-muted" title={event.reason}>
                {reasonLabel(event.reason, t) || t("q.noReply")}
              </span>
            </div>
          ))}
          {(data?.events.length ?? 0) === 0 ? (
            <div className="px-2 py-3 text-[12px] text-faint">
              {error ? error : t("q.noOutages")}
            </div>
          ) : null}
        </div>
      </section>

      <div className="mt-5 text-[11px] tabular-nums text-faint">
        {data
          ? t("q.files", { files: data.files, max: data.maxFiles, dir: data.metricsDir })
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
  const { t } = useI18n();
  const list = slots.length > 0 ? slots : Array.from({ length: 24 }, () => "none");
  return (
    <div className="mt-2 flex h-2.5 w-full items-stretch overflow-hidden rounded-[2px]">
      {list.map((slot, index) => (
        <span
          key={index}
          className="flex-1"
          style={{ background: colorOf(slot) }}
          title={t("q.segment", { label: slotLabel(slot, t), n: index + 1, total: list.length })}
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
      return "var(--stroke)";
  }
}

/** Common failure phrases are mapped to plain language; anything unusual passes through untouched. */
function reasonLabel(raw: string, t: Translate): string {
  if (!raw) return "";
  if (raw.startsWith("controller did not answer")) return t("q.reason.controllerDown");
  if (raw.includes("lease is not active")) return t("q.reason.leaseNotActive");
  return raw;
}

function slotLabel(slot: string, t: Translate): string {  switch (slot) {
    case "ok":
      return t("q.legendHealthy");
    case "degraded":
      return t("q.legendDegraded");
    case "down":
      return t("q.legendDown");
    default:
      return t("q.legendNone");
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
