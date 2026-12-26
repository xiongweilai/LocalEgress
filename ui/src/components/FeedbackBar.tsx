import type { Feedback } from "../App";
import { useI18n } from "../lib/i18n";

/**
 * The notice line under an action strip.
 *
 * Three facts, in this order: what happened (already localized by the caller), the exact fields that came back
 * from the controller, and — when the write is still waiting for the service — what is pending. The Rust
 * sentence stays in the tooltip: it is the technical record, not the sentence a Chinese user has to read.
 *
 * The `×` is always there. A success clears itself after a few seconds; an error or a warning does not, because
 * a failure that disappears on its own is a failure nobody can act on.
 */
export function FeedbackBar({
  feedback,
  onDismiss,
}: {
  feedback: Feedback | null;
  onDismiss?: () => void;
}) {
  const { t } = useI18n();
  if (!feedback) return null;
  const dot =
    feedback.tone === "ok"
      ? "bg-ok"
      : feedback.tone === "bad"
        ? "bg-bad"
        : feedback.tone === "idle"
          ? "bg-[var(--stroke)]"
          : "bg-warn";
  return (
    <div className="mt-3 flex items-start gap-2">
      <span className={`mt-[6px] inline-block h-[6px] w-[6px] shrink-0 rounded-full ${dot}`} />
      <span
        className="min-w-0 flex-1 select-text text-[11.5px] leading-5 text-muted"
        title={feedback.detail ?? feedback.text}
      >
        {feedback.text}
      </span>
      {onDismiss ? (
        <button
          type="button"
          onClick={onDismiss}
          title={t("fb.dismiss")}
          aria-label={t("fb.dismiss")}
          className="-mt-0.5 flex h-5 w-5 shrink-0 items-center justify-center rounded text-[13px] leading-none text-faint transition-colors duration-150 ease-out hover:bg-hover hover:text-ink"
        >
          ×
        </button>
      ) : null}
    </div>
  );
}
