import { useEffect } from "react";
import { useI18n } from "../lib/i18n";
import { GhostButton, PrimaryButton } from "./Primitives";

/**
 * The only modal in the window. It exists for the actions that interrupt traffic (switching the preset,
 * pausing the takeover) — not for confirmation theatre.
 *
 * One plain white card on a light veil: no border, no icon, no colour block. The sentence says what will
 * happen to the connection, and the two buttons are the whole decision.
 */
export interface ConfirmRequest {
  title: string;
  detail: string;
  /** The verb on the committing button: switch / pause / resume. */
  confirmLabel: string;
  run: () => void;
  /**
   * Keep the card open while `run` is pending.
   *
   * The upstream switch needs it: its spinner is bound to the Rust promise, and closing the card first would
   * leave the user looking at a form that has not changed yet — the "fake UI" the trial flagged.
   */
  holdOpen?: boolean;
  /** Label under the spinner while the promise is pending. */
  busyLabel?: string;
}

export function ConfirmDialog({
  request,
  onCancel,
  busy = false,
}: {
  request: ConfirmRequest;
  onCancel: () => void;
  /** True while the command behind this dialog is still pending: every control is disabled, nothing repeats. */
  busy?: boolean;
}) {
  const { t } = useI18n();
  const cancel = () => {
    if (!busy) onCancel();
  };
  useEffect(() => {
    const onKey = (event: KeyboardEvent) => {
      if (event.key === "Escape" && !busy) onCancel();
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [onCancel, busy]);

  return (
    <div
      className="fixed inset-0 z-50 flex items-center justify-center bg-[var(--backdrop)]"
      onMouseDown={cancel}
      role="presentation"
    >
      <div
        role="dialog"
        aria-modal="true"
        aria-label={request.title}
        // Stops a click inside the card from reaching the veil's cancel handler.
        onMouseDown={(event) => event.stopPropagation()}
        className="w-[360px] select-none rounded-xl px-6 pb-5 pt-5 shadow-[0_16px_48px_rgba(17,24,39,0.16)]"
        style={{ background: "var(--card)", backdropFilter: "blur(16px)" }}
      >
        <div className="text-[14px] font-medium leading-5 text-ink">{request.title}</div>
        <p className="mt-2 text-[11.5px] leading-5 text-muted">{request.detail}</p>
        <div className="mt-5 flex items-center justify-end gap-2">
          <GhostButton onClick={cancel} disabled={busy}>
            {t("common.cancel")}
          </GhostButton>
          <PrimaryButton
            onClick={() => {
              if (busy) return;
              if (!request.holdOpen) onCancel();
              request.run();
            }}
            disabled={busy}
          >
            {busy ? (
              <span className="inline-flex items-center gap-2">
                <Spinner />
                {request.busyLabel ?? request.confirmLabel}
              </span>
            ) : (
              request.confirmLabel
            )}
          </PrimaryButton>
        </div>
      </div>
    </div>
  );
}

/** A one-and-a-half-turn ring, pure CSS: nothing here pretends to measure progress it does not know. */
export function Spinner() {
  return (
    <span
      aria-hidden="true"
      className="inline-block h-3 w-3 animate-spin rounded-full border border-current border-t-transparent opacity-70"
    />
  );
}
