import type { AuditReport, LiveSample, StatusSnapshot } from "../lib/ipc";
import {
  curveSegments,
  formatStamp,
  liveFreshness,
  takeoverEvidenceOk,
} from "../lib/derive";
import { useI18n } from "../lib/i18n";
import { SectionLabel, Tag } from "./Primitives";

/**
 * M — real-data projection of the controller, served through status.json by the service.
 * No number is computed or estimated here; `None` renders as "—" with a reason, stale data greys out,
 * and missing curve beats leave a gap instead of an interpolated line.
 */
export function LiveOverview({
  status,
  report,
}: {
  status: StatusSnapshot | null | undefined;
  report: AuditReport | null;
}) {
  const { t } = useI18n();
  const takenOver = status?.takeover?.phase === "taken-over";
  const live = status?.live;
  if (!takenOver || !live) {
    return (
      <section className="card mt-4">
        <SectionLabel>{t("m.title")}</SectionLabel>
        <div className="px-2 py-2 text-[12px] text-faint">{t("m.standby")}</div>
      </section>
    );
  }

  const freshness = liveFreshness(status);
  const stale = freshness === "stale";
  const unavailable = freshness === "unavailable";
  const chainOk = takeoverEvidenceOk(status);
  const segments = curveSegments(live.samples ?? []);
  const scale = Math.max(
    1,
    ...(live.samples ?? []).flatMap((s) => [s.up, s.down]),
  );
  const sourceLine = unavailable
    ? t("m.error", { error: live.error || "no reading" })
    : t("m.source", {
        source: live.source || "controller",
        at: live.updatedAt || "—",
      });

  return (
    <section className="card mt-4" data-live={freshness}>
      <div className="flex flex-wrap items-center gap-2">
        <SectionLabel>{t("m.title")}</SectionLabel>
        <Tag tone={unavailable ? "bad" : stale ? "warn" : "ok"}>
          {unavailable ? t("m.stale") : stale ? t("m.stale") : t("m.fresh")}
        </Tag>
        <span className="ml-auto text-[11px] tabular-nums text-faint">{sourceLine}</span>
      </div>

      <div className="grid grid-cols-2 gap-x-6 gap-y-2 px-2 py-2 text-[12px] sm:grid-cols-4">
        <Metric label={t("m.up")} value={live.upBps} suffix="B/s" muted={stale || unavailable} />
        <Metric label={t("m.down")} value={live.downBps} suffix="B/s" muted={stale || unavailable} />
        <Metric label={t("m.active")} value={live.active} muted={stale || unavailable} />
        <div className="min-w-0">
          <div className="text-[10.5px] uppercase tracking-[0.08em] text-faint">
            {t("m.exitIp")}
          </div>
          <div className="truncate font-medium tabular-nums text-ink">
            {report?.finishedAt && !status?.audit?.expired
              ? `${live.exitIp || "—"}${live.exitCountry ? ` · ${live.exitCountry}` : ""}`
              : "—"}
          </div>
          <div className="truncate text-[10.5px] text-faint">
            {report?.finishedAt && !status?.audit?.expired ? formatStamp(report.finishedAt) : t("zone.noCheck")}
          </div>
        </div>
      </div>

      {/* M4: one polyline per contiguous run of real 1 s samples; gaps stay blank. */}
      <div className="px-2 pb-2">
        <div className="mb-1 flex items-center justify-between text-[10.5px] text-faint">
          <span>{t("m.curve")}</span>
          <span className="tabular-nums">{(live.samples ?? []).length} / 60</span>
        </div>
        <TrafficCurve segments={segments} scale={scale} muted={stale || unavailable} />
      </div>

      {/* M3: adapter + ifIndex, default route owner, last verify — any mismatch degrades the capsule. */}
      <div className="border-t border-[var(--stroke)]/60 px-2 py-2">
        <div className="mb-1 flex items-center gap-2 text-[10.5px] uppercase tracking-[0.08em] text-faint">
          <span>{t("m.chain")}</span>
          {!chainOk ? <Tag tone="warn">{t("m.degraded")}</Tag> : null}
        </div>
        <div className="grid gap-1 text-[11.5px] text-muted sm:grid-cols-3">
          <div>
            <span className="text-faint">{t("m.adapter")}: </span>
            <span className="tabular-nums">
              {live.adapterName || "—"}{live.adapterIfIndex ? ` · if${live.adapterIfIndex}` : ""}
            </span>
          </div>
          <div>
            <span className="text-faint">{t("m.route")}: </span>
            <span>{live.defaultRouteOwner || "—"}</span>
          </div>
          <div>
            <span className="text-faint">{t("m.verify")}: </span>
            <span className="tabular-nums">
              {live.verifyResult || "—"}{live.verifyAt ? ` · ${formatStamp(live.verifyAt)}` : ""}
            </span>
          </div>
        </div>
      </div>

      <div className="border-t border-[var(--stroke)]/60 px-2 pt-2">
        <div className="mb-1 text-[10.5px] uppercase tracking-[0.08em] text-faint">{t("m.rows")}</div>
        {(live.rows ?? []).length === 0 ? (
          <div className="text-[11.5px] text-faint">{t("m.noRows")}</div>
        ) : (
          <div className="max-h-[210px] overflow-y-auto text-[11px]">
            {live.rows.map((row, index) => (
              <div
                key={`${index}-${row.destination}`}
                className="grid grid-cols-[90px_minmax(0,1fr)_90px_90px] gap-2 border-b border-[var(--stroke)]/50 py-1 last:border-b-0"
              >
                <span className="truncate text-ink" title={row.process}>{row.process || "—"}</span>
                <span className="truncate text-muted" title={row.destination}>{row.destination || "—"}</span>
                <span className="truncate text-faint" title={row.rule}>{row.rule || "—"}</span>
                <span className="truncate text-faint" title={row.outbound}>{row.outbound || "—"}</span>
              </div>
            ))}
          </div>
        )}
      </div>
    </section>
  );
}

function Metric({ label, value, suffix = "", muted }: { label: string; value: number | null; suffix?: string; muted: boolean }) {
  return (
    <div className="min-w-0">
      <div className="text-[10.5px] uppercase tracking-[0.08em] text-faint">{label}</div>
      <div className={`truncate font-medium tabular-nums ${muted ? "text-faint" : "text-ink"}`}>
        {value === null || value === undefined ? "—" : `${value.toLocaleString("zh-CN")}${suffix}`}
      </div>
    </div>
  );
}

function TrafficCurve({ segments, scale, muted }: { segments: LiveSample[][]; scale: number; muted: boolean }) {
  const width = 640;
  const height = 68;
  const x = (index: number, total: number) => (total <= 1 ? width / 2 : (index / (total - 1)) * width);
  const y = (value: number) => height - 4 - (value / scale) * (height - 8);
  return (
    <svg viewBox={`0 0 ${width} ${height}`} className="h-[68px] w-full" role="img" aria-label="real traffic samples">
      <line x1="0" y1={height - 4} x2={width} y2={height - 4} stroke="var(--stroke)" strokeWidth="1" />
      {segments.map((segment, segmentIndex) => {
        const up = segment.map((s, i) => `${x(i, segment.length).toFixed(1)},${y(s.up).toFixed(1)}`).join(" ");
        const down = segment.map((s, i) => `${x(i, segment.length).toFixed(1)},${y(s.down).toFixed(1)}`).join(" ");
        return (
          <g key={segmentIndex} opacity={muted ? 0.35 : 1}>
            <polyline fill="none" stroke="var(--blue)" strokeWidth="1.6" points={up} />
            <polyline fill="none" stroke="var(--ok)" strokeWidth="1.6" points={down} />
          </g>
        );
      })}
    </svg>
  );
}
