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
}

export function ConfirmDialog({
  request,
  onCancel,
}: {
  request: ConfirmRequest;
  onCancel: () => void;
}) {
  const { t } = useI18n();
  useEffect(() => {
    const onKey = (event: KeyboardEvent) => {
      if (event.key === "Escape") onCancel();
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [onCancel]);

  return (
    <div
      className="fixed inset-0 z-50 flex items-center justify-center bg-black/10"
      onMouseDown={onCancel}
      role="presentation"
    >
      <div
        role="dialog"
        aria-modal="true"
        aria-label={request.title}
        // Stops a click inside the card from reaching the veil's cancel handler.
        onMouseDown={(event) => event.stopPropagation()}
        className="w-[360px] select-none rounded-xl bg-white px-6 pb-5 pt-5 shadow-[0_16px_48px_rgba(17,24,39,0.16)]"
      >
        <div className="text-[14px] font-medium leading-5 text-ink">{request.title}</div>
        <p className="mt-2 text-[11.5px] leading-5 text-muted">{request.detail}</p>
        <div className="mt-5 flex items-center justify-end gap-2">
          <GhostButton onClick={onCancel}>{t("common.cancel")}</GhostButton>
          <PrimaryButton
            onClick={() => {
              onCancel();
              request.run();
            }}
          >
            {request.confirmLabel}
          </PrimaryButton>
        </div>
      </div>
    </div>
  );
}
