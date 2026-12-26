import { useState } from "react";
import * as ipc from "../lib/ipc";
import type { ResolveDto } from "../lib/ipc";
import { compatTestDomain, isFakeIpv4 } from "../lib/derive";
import { useI18n } from "../lib/i18n";
import type { Translate } from "../lib/i18n";
import { Dot, GhostButton, Spinner } from "./Primitives";

type Verdict =
  | { kind: "idle" }
  | { kind: "fake"; ip: string }
  | { kind: "public"; ip: string }
  | { kind: "none" }
  | { kind: "fail"; reason: string };

function classify(result: ResolveDto | null, failReason: string): Verdict {
  if (failReason) return { kind: "fail", reason: failReason };
  if (!result) return { kind: "idle" };
  if (result.error) return { kind: "fail", reason: result.error };
  const ip = result.ips[0];
  if (!ip) return { kind: "none" };
  return isFakeIpv4(ip) ? { kind: "fake", ip } : { kind: "public", ip };
}

function verdictTone(v: Verdict): "ok" | "warn" | "bad" | "idle" {
  switch (v.kind) {
    case "public":
      return "ok";
    case "fake":
      return "warn";
    case "none":
      return "warn";
    default:
      return "bad";
  }
}

function verdictText(v: Verdict, t: Translate): string {
  switch (v.kind) {
    case "fake":
      return t("ck.resolveFake", { ip: v.ip });
    case "public":
      return t("ck.resolvePublic", { ip: v.ip });
    case "none":
      return t("ck.resolveNone");
    case "fail":
      return t("ck.resolveFail", { reason: v.reason });
    default:
      return "";
  }
}

/**
 * The agent-compat "verify resolution" entry: one async button that looks up the first compat domain
 * through the system resolver, then reports a fake-ip (198.18.0.0/15), a real public IP, or the failure
 * reason in plain language. The lookup never blocks the UI: the Rust command is bounded by its own timeout.
 */
export function ResolveCheck({
  domains,
  onOpenSettings,
  showEnable = true,
}: {
  /** Current compat list (raw entries, one per line already split). */
  domains: string[];
  /** When present, the fake-ip verdict offers a shortcut to the settings page to enable compat. */
  onOpenSettings?: () => void;
  /** Hide the built-in enable button when the host row already carries one (Checks page), so there is only one. */
  showEnable?: boolean;
}) {
  const { t } = useI18n();
  const [running, setRunning] = useState(false);
  const [result, setResult] = useState<ResolveDto | null>(null);
  const [failReason, setFailReason] = useState("");

  const run = async () => {
    setRunning(true);
    setResult(null);
    setFailReason("");
    try {
      setResult(await ipc.resolveDomain(target));
    } catch (err) {
      setFailReason(ipc.errorText(err));
    } finally {
      setRunning(false);
    }
  };

  const verdict = classify(result, failReason);
  const target = compatTestDomain(domains);

  return (
    <div className="mt-2">
      <div className="flex flex-wrap items-center gap-2">
        <GhostButton onClick={() => void run()} disabled={running} title={t("ck.verifyResolveTitle")}>
          {running ? <Spinner /> : null}
          {running ? t("ck.verifying") : `${t("ck.verifyResolve")} ${target}`}
        </GhostButton>
        {verdict.kind === "fake" && onOpenSettings && showEnable ? (
          <GhostButton onClick={onOpenSettings} title={t("set.agentCompat")}>
            {t("set.agentCompatEnable")}
          </GhostButton>
        ) : null}
      </div>
      {verdict.kind !== "idle" ? (
        <div className="mt-1.5 flex items-center gap-2 text-[11.5px]" title={verdictText(verdict, t)}>
          <Dot tone={verdictTone(verdict)} size={6} />
          <span className="text-muted">{verdictText(verdict, t)}</span>
        </div>
      ) : null}
    </div>
  );
}
