/*
 * ExportTools — the single home for "export / open / look at logs".
 *
 * Everything the old `Diagnostics` page buried one level deep lives here as three plain tool cards:
 * export a redacted diagnostic bundle, open the install directory, and read the tail of a runtime
 * log. No nested navigation, no second copy of the same button elsewhere in the app.
 */
import { useCallback, useEffect, useState } from "react";
import { errorText, readLogTail } from "../lib/ipc";
import type { DiagDto, LogTailDto } from "../lib/ipc";
import { logLabel } from "../lib/derive";
import { useI18n } from "../lib/i18n";
import { GhostButton, SectionLabel } from "../components/Primitives";

const logNames = ["watcher.log", "guard.log", "upstream-switch.log"];

export function ExportTools({
  diag,
  diagError,
  onExport,
  exporting,
  onOpenRoot,
  rootLabel,
}: {
  diag: DiagDto | null;
  diagError: string;
  onExport: () => void;
  exporting: boolean;
  onOpenRoot: () => void;
  rootLabel: string;
}) {
  const { t } = useI18n();
  const [name, setName] = useState(logNames[0]);
  const [tail, setTail] = useState<LogTailDto | null>(null);
  const [error, setError] = useState("");

  const load = useCallback(async (which: string) => {
    try {
      setTail(await readLogTail(which, 20));
      setError("");
    } catch (err) {
      setError(errorText(err));
    }
  }, []);

  useEffect(() => {
    void load(name);
  }, [name, load]);

  return (
    <div className="grid gap-3 md:grid-cols-2">
      <section className="atlas-glass p-4">
        <SectionLabel>{t("ck.export")}</SectionLabel>
        <p className="mt-1.5 text-[12px] leading-relaxed text-muted">
          {diag ? t("ck.diagFiles", {
            files: diag.files,
            absent: diag.absent,
            secrets: diag.secrets,
            ips: diag.ips,
            paths: diag.maskedPaths,
          }) : t("zone.tools.exportNote")}
        </p>
        <div className="mt-2 break-all font-mono text-[11px] leading-5 text-faint">
          {diag ? (diag.dryRun ? t("ck.dryRun") : diag.path || "—") : "—"}
        </div>
        {diagError ? <div className="mt-1 text-[11.5px] text-bad">{diagError}</div> : null}
        <div className="mt-3">
          <GhostButton onClick={onExport} disabled={exporting} title={t("ck.exportTitle")}>
            {exporting ? t("ck.exporting") : t("ck.export")}
          </GhostButton>
        </div>
      </section>

      <section className="atlas-glass p-4">
        <SectionLabel>{t("ck.openRoot")}</SectionLabel>
        <p className="mt-1.5 text-[12px] leading-relaxed text-muted">{t("zone.tools.rootNote")}</p>
        <div className="mt-2 break-all font-mono text-[11px] leading-5 text-faint">{rootLabel || "—"}</div>
        <div className="mt-3">
          <GhostButton onClick={onOpenRoot} title={t("ck.openRootTitle")}>
            {t("ck.openRoot")}
          </GhostButton>
        </div>
      </section>

      <section className="atlas-glass p-4 md:col-span-2">
        <div className="flex flex-wrap items-center gap-1">
          <SectionLabel>{t("ck.logTail")}</SectionLabel>
          {logNames.map((item) => (
            <button
              key={item}
              type="button"
              onClick={() => setName(item)}
              className={[
                "reveal inline-flex h-7 items-center rounded-full px-2.5 text-[11.5px] transition-colors duration-150",
                item === name ? "bg-[var(--hover)] text-ink" : "text-faint hover:text-muted",
              ].join(" ")}
            >
              {logLabel(item, t)}
            </button>
          ))}
          {tail ? (
            <span className="ml-1 text-[11px] tabular-nums text-faint">
              {t("ck.logLines", { n: tail.lines.length, total: tail.totalLines })}
            </span>
          ) : null}
        </div>
        <div className="atlas-glass mt-2 max-h-[220px] select-text overflow-auto p-2">
          {tail && tail.lines.length > 0 ? (
            <pre className="whitespace-pre-wrap break-words font-mono text-[11px] leading-[18px] text-muted">
              {tail.lines.join("\n")}
            </pre>
          ) : (
            <div className="py-2 text-[11.5px] text-faint">{tail?.error || error || t("ck.empty")}</div>
          )}
        </div>
      </section>
    </div>
  );
}
