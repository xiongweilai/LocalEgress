import type { StatusSnapshot } from "../lib/ipc";
import { plainReasonText, takeoverBusy, takeoverIntent, takeoverMismatchText } from "../lib/derive";
import { useI18n } from "../lib/i18n";
import { GhostButton, Tag } from "./Primitives";

/**
 * K1/K2/K5 — the one active-takeover control, shared by 状态总览 and 补位中心 from the same status source.
 * The window only drops a request; heal → spawn → verify (30 s) → release all belong to the service.
 */
export function TakeoverControl({
  status,
  onTakeover,
  busy,
  emphasis = false,
  bare = false,
}: {
  status: StatusSnapshot | null | undefined;
  onTakeover: (intent: "takeover" | "release") => void;
  busy: boolean;
  /** 总览 hero 用大按钮；补位中心保持原来的小控件。 */
  emphasis?: boolean;
  /** The hero already states the phase in its headline, so it asks for the button only. */
  bare?: boolean;
}) {
  const { t } = useI18n();
  const phase = status?.takeover?.phase ?? "standby";
  const intent = takeoverIntent(status);
  const inFlight = takeoverBusy(status);
  const mismatch = takeoverMismatchText(status);
  const working = busy || inFlight;

  return (
    <div className="flex flex-wrap items-center justify-center gap-2 text-[11.5px]">
      <GhostButton
        data-takeover={intent}
        onClick={() => onTakeover(intent)}
        disabled={working || !status}
        title={t("k.intro")}
        className={emphasis ? "atlas-cta" : undefined}
      >
        {working
          ? phase === "releasing"
            ? t("k.releaseProgress")
            : t("k.enterProgress")
          : intent === "release"
            ? t("k.release")
            : t("k.takeover")}
      </GhostButton>
      {bare ? null : (
        <Tag tone={phase === "taken-over" ? "ok" : inFlight ? "warn" : "neutral"}>
          {phase === "taken-over"
            ? t("k.takeoverDone")
            : phase === "entering"
              ? t("k.enterProgress")
              : phase === "releasing"
                ? t("k.releaseProgress")
                : t("k.standby")}
        </Tag>
      )}
      {/* v6.1.2: this pill can be a whole sentence — let it wrap inside the card instead of stretching the
          hero row and pushing the buttons off-centre. */}
      {mismatch ? (
        <Tag tone="warn" className="max-w-full whitespace-normal break-words text-left leading-snug">
          {mismatch}
        </Tag>
      ) : null}
      {status?.takeover?.reason && !mismatch ? (
        <span className="max-w-full break-words text-faint">
          {t("k.reason")}: {plainReasonText(status.takeover.reason)}
        </span>
      ) : null}
      {/* 6.0.3: the raw step log (`kill-gate: clear`, `spawn: ok`) is gone from the surface — the full-width
          stage band under the nav now says the same thing in four plain sentences. */}
    </div>
  );
}
