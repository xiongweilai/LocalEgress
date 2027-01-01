import { useId } from "react";

/**
 * FluidOrb — the 32 px mark in the title bar.
 *
 * Two organic blobs, each with its own radial ramp, counter-rotating at different speeds (7.5 s / 9.5 s).
 * Because both groups rotate around the same 16,16 origin the silhouette keeps deforming and re-forming
 * without ever looking like a spinning logo. The palette is driven by `data-tone` in atlas.css, so the
 * mark itself reports the machine state: mint = carried safely, rose = conflict / leak, grey = standby.
 *
 * `busy` is the only state that changes tempo: rotation drops to 2.2 s / 1.7 s and the orb scales to 1.06,
 * which reads as "working" without a spinner. `prefers-reduced-motion` freezes both groups (atlas.css).
 */
export type OrbTone = "safe" | "bad" | "idle" | "stopped" | "warn";

export function FluidOrb({
  tone = "idle",
  busy = false,
  size = 32,
}: {
  tone?: OrbTone;
  busy?: boolean;
  size?: number;
}) {
  const uid = useId().replace(/[^a-zA-Z0-9]/g, "");
  const a = `fo-a-${uid}`;
  const b = `fo-b-${uid}`;

  return (
    <span
      className={`fluid-orb ${busy ? "is-busy" : ""}`}
      data-tone={tone}
      style={{ width: size, height: size }}
      role="img"
      aria-label={
        tone === "safe"
          ? "safe"
          : tone === "bad"
            ? "conflict"
            : tone === "stopped"
              ? "service stopped"
              : tone === "warn"
                ? "needs verification"
                : "standby"
      }
    >
      <svg viewBox="0 0 32 32" fill="none" aria-hidden>
        <defs>
          <radialGradient id={a} cx="34%" cy="28%" r="78%">
            <stop offset="0%" stopColor="var(--fo-a)" />
            <stop offset="58%" stopColor="var(--fo-b)" />
            <stop offset="100%" stopColor="var(--fo-c)" />
          </radialGradient>
          <radialGradient id={b} cx="62%" cy="70%" r="72%">
            <stop offset="0%" stopColor="var(--fo-a)" stopOpacity="0.92" />
            <stop offset="62%" stopColor="var(--fo-b)" />
            <stop offset="100%" stopColor="var(--fo-c)" />
          </radialGradient>
        </defs>
        <g className="fo-a">
          <path
            d="M16 1.8c2.9 0 3.7 3.2 6.5 3.9 2.9.8 5.8-.7 7.1 1.7 1.3 2.5-1.1 4.9-.8 7.8.3 2.9 3 4.8 1.5 7.4-1.4 2.5-4.8 1.7-7.1 3.5-2.3 1.7-2.6 5.1-5.5 5.2-2.9.1-3.9-3.1-6.7-3.8-2.9-.7-5.7.9-7.1-1.6-1.4-2.4 1.1-4.8.8-7.7-.3-2.9-3.1-4.8-1.6-7.4 1.4-2.6 4.8-1.7 7-3.5 2.2-1.8 3-5.5 5.9-5.5Z"
            fill={`url(#${a})`}
          />
        </g>
        <g className="fo-b">
          <path
            d="M16 3.5c2.5-.2 4.1 2.2 6.4 2.9 2.4.7 4.9.1 6.1 2.1 1.2 2.1-.6 4.3-.4 6.8.2 2.5 2.3 4.3 1.1 6.5-1.1 2.1-3.9 1.7-5.9 3.2-2 1.5-2.5 4.2-4.9 4.4-2.5.1-3.8-2.4-6.2-3.1-2.4-.7-4.9.1-6.1-2-1.2-2.1.7-4.3.5-6.8-.2-2.5-2.4-4.2-1.2-6.4 1.2-2.2 3.9-1.8 5.9-3.3 2-1.5 2.2-4.1 4.7-4.3Z"
            fill={`url(#${b})`}
            opacity="0.72"
          />
        </g>
      </svg>
    </span>
  );
}
