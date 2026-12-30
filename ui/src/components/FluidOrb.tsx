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
export type OrbTone = "safe" | "bad" | "idle";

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
      aria-label={tone === "safe" ? "safe" : tone === "bad" ? "conflict" : "standby"}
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
            d="M16 2.4c3.7 0 6.3 1.9 9 4.2 2.5 2.1 4.6 4.3 4.6 8.3 0 4.4-2.5 6.7-5 8.8-2.6 2.1-5.5 3.9-8.9 3.9-3.7 0-6.7-1.8-9.3-4C4 21.2 2 19 2 14.6c0-4.1 2.2-6.6 4.9-8.6C9.5 4.3 12.4 2.4 16 2.4Z"
            fill={`url(#${a})`}
          />
        </g>
        <g className="fo-b">
          <path
            d="M17.2 5.1c3.3-.4 6.5 1.6 8.1 4.7 1.5 3 1 6.7-1 9.4-1.9 2.6-5.3 4.4-8.7 4.2-3.4-.2-6.4-2.3-8-5.3-1.5-3-1.1-6.5.9-9.1 1.7-2.3 5-3.6 8.7-3.9Z"
            fill={`url(#${b})`}
            opacity="0.9"
          />
        </g>
      </svg>
    </span>
  );
}
