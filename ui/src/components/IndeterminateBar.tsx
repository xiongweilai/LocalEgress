/**
 * IndeterminateBar — the Material 3 two-segment indeterminate progress bar.
 *
 * A 4 px rounded track (`--track-bg`) with two segments that travel at different rates: the primary
 * (slower, wider) leads, the secondary (faster, narrower) overtakes it, and both recycle on the same clock
 * so the motion never stutters at the wrap. Tone only swaps the two colours; the geometry is fixed.
 *
 * It is decorative-plus-honest: `role="progressbar"` with no `aria-valuenow`, because an indeterminate bar
 * genuinely does not know how far along it is.
 */
export type BarTone = "default" | "mint" | "clay" | "rose";

export function IndeterminateBar({
  tone = "default",
  label,
}: {
  tone?: BarTone;
  label?: string;
}) {
  return (
    <div
      className="atlas-m3"
      data-tone={tone}
      role="progressbar"
      aria-valuetext={label}
      aria-label={label ?? "working"}
    />
  );
}
