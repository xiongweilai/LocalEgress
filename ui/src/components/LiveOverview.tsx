import type { AuditReport, LiveSample, StatusSnapshot } from "../lib/ipc";
import {
  curveSegments,
  formatStamp,
  liveFreshness,
  takeoverEvidenceOk,
} from "../lib/derive";
import { useI18n } from "../lib/i18n";
import { Tag } from "./Primitives";

/**
 * M — real-data projection of the controller, served through status.json by the service.
 * No number is computed or estimated here; `None` renders as "—" with a reason, stale data greys out,
 * and missing curve beats leave a gap instead of an interpolated line.
 *
 * v6.0 B4: drawn as the sheet's full-width chart card — a head row (title + source line + two legend
 * badges), a 150 px curve, and a dashed empty frame that says why there is nothing to draw yet.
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
      <section className="atlas-glass mt-4 p-[20px] px-[22px]" data-live="standby">
        <div className="flex flex-wrap items-center justify-between gap-3">
          <div>
            <div className="text-[14px] font-semibold text-ink">{t("m.title")}</div>
            <div className="mt-1 text-[12px] text-muted">{t("m.curve")}</div>
          </div>
        </div>
        <div className="atlas-empty mt-3.5 h-[150px]">{t("m.standby")}</div>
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
    <section className="atlas-glass mt-4 p-[20px] px-[22px]" data-live={freshness}>
      <div className="mb-3.5 flex flex-wrap items-center justify-between gap-3">
        <div className="min-w-0">
          <div className="text-[14px] font-semibold text-ink">{t("m.title")}</div>
          <div className="mt-1 truncate text-[12px] tabular-nums text-muted">{sourceLine}</div>
        </div>
        <div className="flex items-center gap-2">
          <Tag tone={stale || unavailable ? "warn" : "ok"}>{stale || unavailable ? t("m.stale") : t("m.fresh")}</Tag>
          <Tag tone="ok">{`● ${t("m.down")}`}</Tag>
          <Tag tone="info">{`● ${t("m.up")}`}</Tag>
        </div>
      </div>

      <div className="grid grid-cols-2 gap-x-6 gap-y-2 text-[12px] sm:grid-cols-4">
        <Metric label={t("m.up")} value={live.upBps} suffix="B/s" muted={stale || unavailable} />
        <Metric label={t("m.down")} value={live.downBps} suffix="B/s" muted={stale || unavailable} />
        <Metric label={t("m.active")} value={live.active} muted={stale || unavailable} />
        <div className="min-w-0">
          <div className="text-[11px] text-muted">{t("m.exitIp")}</div>
          <div className="truncate font-medium tabular-nums text-ink">
            {report?.finishedAt && !status?.audit?.expired
              ? `${live.exitIp || "—"}${live.exitCountry ? ` · ${live.exitCountry}` : ""}`
              : "—"}
          </div>
          <div className="truncate text-[11px] text-faint">
            {report?.finishedAt && !status?.audit?.expired ? formatStamp(report.finishedAt) : t("zone.noCheck")}
          </div>
        </div>
      </div>

      {/* M4: one polyline per contiguous run of real 1 s samples; gaps stay blank. */}
      <div className="mt-3">
        <div className="mb-1.5 flex items-center justify-between text-[11px] text-faint">
          <span>{t("m.curve")}</span>
          <span className="tabular-nums">{(live.samples ?? []).length} / 60</span>
        </div>
        <TrafficCurve segments={segments} scale={scale} muted={stale || unavailable} />
      </div>

      {/* M3: adapter + ifIndex, default route owner, last verify — any mismatch degrades the capsule. */}
      <div className="mt-3 border-t border-line pt-3">
        <div className="mb-1.5 flex items-center gap-2 text-[11px] text-muted">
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
    </section>
  );
}

function Metric({ label, value, suffix = "", muted }: { label: string; value: number | null; suffix?: string; muted: boolean }) {
  return (
    <div className="min-w-0">
      <div className="text-[11px] text-muted">{label}</div>
      <div className={`truncate font-semibold tabular-nums ${muted ? "text-faint" : "text-ink"}`}>
        {value === null || value === undefined ? "—" : `${value.toLocaleString("zh-CN")}${suffix}`}
      </div>
    </div>
  );
}

function TrafficCurve({ segments, scale, muted }: { segments: LiveSample[][]; scale: number; muted: boolean }) {
  const width = 800;
  const height = 150;
  const x = (index: number, total: number) => (total <= 1 ? width / 2 : (index / (total - 1)) * width);
  const y = (value: number) => height - 6 - (value / scale) * (height - 16);
  return (
    <svg
      viewBox={`0 0 ${width} ${height}`}
      className="h-[150px] w-full"
      preserveAspectRatio="none"
      role="img"
      aria-label="real traffic samples"
    >
      <line x1="0" y1={height - 5} x2={width} y2={height - 5} stroke="var(--stroke)" strokeWidth="1" />
      {segments.map((segment, segmentIndex) => {
        const up = segment.map((s, i) => `${x(i, segment.length).toFixed(1)},${y(s.up).toFixed(1)}`).join(" ");
        const down = segment.map((s, i) => `${x(i, segment.length).toFixed(1)},${y(s.down).toFixed(1)}`).join(" ");
        const downArea = `${down} L${width},${height} L0,${height} Z`;
        return (
          <g key={segmentIndex} opacity={muted ? 0.35 : 1}>
            <path d={downArea} fill="url(#leDownWash)" />
            <polyline fill="none" stroke="var(--blue)" strokeWidth="2.2" strokeLinecap="round" points={up} />
            <polyline fill="none" stroke="var(--ok)" strokeWidth="2.6" strokeLinecap="round" points={down} />
          </g>
        );
      })}
      <defs>
        <linearGradient id="leDownWash" x1="0" y1="0" x2="0" y2="1">
          <stop offset="0%" stopColor="var(--ok)" stopOpacity="0.24" />
          <stop offset="100%" stopColor="var(--ok)" stopOpacity="0" />
        </linearGradient>
      </defs>
    </svg>
  );
}
