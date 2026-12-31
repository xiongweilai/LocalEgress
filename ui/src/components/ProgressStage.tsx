import { IndeterminateBar } from "./IndeterminateBar";
import type { BarTone } from "./IndeterminateBar";

/**
 * ProgressStage — what "working" looks like in v6.0.
 *
 * The v6.0 sheet runs this as a full-width band directly under the zone nav: a shimmer-swept headline says
 * *what* is happening, one grey line says *where* it is happening (DoH · 竞争 TUN · SMHNR …) and a 340 px
 * Material 3 bar carries the motion. The same component, `boxed`, becomes the raised white card of the 3 s
 * tray-quit overlay, so a slow operation always has a sentence attached to it instead of a bare spinner.
 */
export function ProgressStage({
  title,
  detail,
  note,
  tone = "default",
  boxed = false,
  className = "",
}: {
  title: string;
  detail?: string;
  /** Small tabular line under the bar (the quit overlay's countdown). */
  note?: string;
  tone?: BarTone;
  boxed?: boolean;
  className?: string;
}) {
  return (
    <div
      className={["atlas-stage", boxed ? "is-boxed" : "", className].join(" ").trim()}
      data-tone={tone}
      role="status"
      aria-live="polite"
    >
      <div>
        <span className="atlas-stage-title">{title}</span>
      </div>
      {detail ? <div className="atlas-stage-sub">{detail}</div> : null}
      <div className="atlas-stage-bar">
        <IndeterminateBar tone={tone} label={title} />
      </div>
      {note ? <div className="atlas-stage-note">{note}</div> : null}
    </div>
  );
}
