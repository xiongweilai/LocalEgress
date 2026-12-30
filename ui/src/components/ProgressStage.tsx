import { IndeterminateBar } from "./IndeterminateBar";
import type { BarTone } from "./IndeterminateBar";

/**
 * ProgressStage — what "working" looks like in v6.0.
 *
 * A solid neutral card (no glass, no floating ring): a shimmer-swept headline says *what* is happening,
 * one grey line says *where* it is happening (DoH · 竞争 TUN · SMHNR …), and the Material 3 bar at the
 * bottom carries the motion. It replaces every free-standing spinner in the app, including the 3 s tray
 * quit overlay, so a slow operation always has a sentence attached to it.
 */
export function ProgressStage({
  title,
  detail,
  tone = "clay",
  className = "",
}: {
  title: string;
  detail?: string;
  tone?: BarTone;
  className?: string;
}) {
  return (
    <div className={`atlas-stage ${className}`} role="status" aria-live="polite">
      <div className="atlas-stage-title">{title}</div>
      {detail ? <div className="atlas-stage-sub">{detail}</div> : null}
      <div className="atlas-stage-bar">
        <IndeterminateBar tone={tone} label={title} />
      </div>
    </div>
  );
}
