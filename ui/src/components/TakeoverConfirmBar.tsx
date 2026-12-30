import { TAKEOVER_CONFIRM_SECONDS, confirmRemaining, type TakeoverConfirm } from "../lib/derive";
import { useI18n } from "../lib/i18n";
import { GhostButton, PrimaryButton } from "./Primitives";

/**
 * v5.1 — 30 秒确认条.
 *
 * A takeover that lands without anyone looking at it is how the field machine ended up with only the
 * internet and no LAN: the tunnel was up, the default route was its own, and nothing in the window said
 * "check this now". The bar sits under the zone navigation, so it is visible on **every** tab, counts down
 * from 30, and states exactly what the two buttons will do.
 *
 * It owns no timer: `App` ticks the clock and decides with `confirmVerdict`, so a manual release, a tray
 * Quit or an expiry can never race into two releases.
 */
export function TakeoverConfirmBar({
  window,
  now,
  busy,
  onKeep,
  onRelease,
}: {
  window: TakeoverConfirm;
  now: number;
  busy: boolean;
  onKeep: () => void;
  onRelease: () => void;
}) {
  const { t } = useI18n();
  const left = confirmRemaining(window, now);
  return (
    <div
      role="status"
      aria-live="polite"
      data-confirm="takeover"
      className="relative z-[2] mx-9 mt-3 overflow-hidden rounded-[14px] px-4 py-2.5"
      style={{
        // v6.0 B3: a solid bar, not a wash. White surface + single clay hairline, readable on any canvas.
        background: "var(--card)",
        border: "1px solid rgba(217, 107, 67, 0.42)",
        boxShadow: "var(--shadow)",
      }}
    >
      <div className="flex flex-wrap items-center gap-x-3 gap-y-2">
        <span className="text-[13px] font-medium tabular-nums text-ink">{left}s</span>
        <span className="min-w-[240px] flex-1 text-[12px] leading-snug text-muted">
          {t("confirm.takeover", { s: left })}
        </span>
        <PrimaryButton onClick={onKeep} disabled={busy} title={t("confirm.keepTitle")}>
          {t("confirm.keep")}
        </PrimaryButton>
        <GhostButton onClick={onRelease} disabled={busy} title={t("confirm.releaseTitle")}>
          {busy ? t("k.releaseProgress") : t("confirm.release")}
        </GhostButton>
      </div>
      {/* The countdown itself is the progress: the amber bar empties as the 30 s runs out. */}
      <div
        className="relative mt-2 h-1 overflow-hidden rounded-full"
        style={{ background: "var(--track-bg)" }}
        role="progressbar"
        aria-valuemin={0}
        aria-valuemax={TAKEOVER_CONFIRM_SECONDS}
        aria-valuenow={left}
        aria-valuetext={`${left}s`}
      >
        <span
          aria-hidden
          className="absolute inset-y-0 left-0 rounded-full"
          style={{
            width: `${Math.max(0, Math.min(100, (left / TAKEOVER_CONFIRM_SECONDS) * 100))}%`,
            background: "var(--amber)",
            transition: "width 0.9s linear",
          }}
        />
      </div>
    </div>
  );
}
