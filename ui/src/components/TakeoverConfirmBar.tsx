import { confirmRemaining, type TakeoverConfirm } from "../lib/derive";
import { useI18n } from "../lib/i18n";
import { GhostButton, PrimaryButton, Spinner } from "./Primitives";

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
      className="relative z-[2] mx-9 mt-3 flex flex-wrap items-center gap-x-3 gap-y-2 rounded-xl border border-warn/40 bg-warn/[0.07] px-4 py-2.5"
    >
      <span className="text-[13px] font-medium tabular-nums text-ink">{left}s</span>
      <span className="min-w-[240px] flex-1 text-[12px] leading-snug text-muted">
        {t("confirm.takeover", { s: left })}
      </span>
      <PrimaryButton onClick={onKeep} disabled={busy} title={t("confirm.keepTitle")}>
        {t("confirm.keep")}
      </PrimaryButton>
      <GhostButton onClick={onRelease} disabled={busy} title={t("confirm.releaseTitle")}>
        {busy ? <Spinner /> : null}
        {busy ? t("k.releaseProgress") : t("confirm.release")}
      </GhostButton>
    </div>
  );
}
