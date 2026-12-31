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
 *
 * v6.0 B4: the sheet's shape — a solid white card with one clay hairline, a 34 px clay timer ring on the
 * left, the sentence in two lines, and the amber countdown strip kept underneath.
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
      className="relative z-[2] mx-auto mt-3 w-full max-w-[1120px] overflow-hidden rounded-[20px] px-[18px] py-3"
      style={{
        // A solid card, not a wash: white surface + single clay hairline, readable on any canvas.
        background: "var(--card)",
        border: "1px solid rgba(217, 107, 67, 0.38)",
        boxShadow: "0 12px 30px -16px rgba(217, 107, 67, 0.45)",
      }}
    >
      <div className="flex flex-wrap items-center gap-x-3 gap-y-2">
        <span
          className="grid h-[34px] w-[34px] shrink-0 place-items-center rounded-full text-[12px] font-bold tabular-nums"
          style={{ background: "var(--clay-soft)", color: "var(--clay)" }}
          aria-hidden
        >
          {left}s
        </span>
        <span className="min-w-[240px] flex-1">
          <span className="block text-[13px] font-semibold text-ink">{t("confirm.title")}</span>
          <span className="mt-0.5 block text-[12px] leading-snug text-muted">{t("confirm.note", { s: left })}</span>
        </span>
        <PrimaryButton onClick={onKeep} disabled={busy} title={t("confirm.keepTitle")}>
          {t("confirm.keep")}
        </PrimaryButton>
        <GhostButton onClick={onRelease} disabled={busy} title={t("confirm.releaseTitle")}>
          {busy ? t("k.releaseProgress") : t("confirm.release")}
        </GhostButton>
      </div>
      {/* The countdown itself is the progress: the amber strip empties as the 30 s runs out. */}
      <div
        className="relative mt-2.5 h-1 overflow-hidden rounded-full"
        style={{ background: "var(--amber-soft)" }}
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
