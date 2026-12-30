import { useEffect, useState } from "react";
import * as ipc from "../lib/ipc";
import type { CoreInfoDto, ReloadReportDto, RulesDto, SnapshotDto } from "../lib/ipc";
import { useI18n } from "../lib/i18n";
import { Dot, GhostButton, SectionLabel, Tag } from "../components/Primitives";

/** How many rules the collapsed card shows before "expand all" (`前 N 条 + 展开全部`). */
const RULE_PREVIEW = 5;

/**
 * H2 核心管理 — "谁在干活、能不能换".
 *
 * The switch entry moves out of the retired Settings advanced section. Core identity, `tun.enable`
 * (read from the generated YAML by the service), the fingerprint checklist (process / adapter / fake-IP
 * pool) and the automatic-rollback notice all come from service-collected data; the GUI never talks to
 * the core controller and never computes a fingerprint verdict.
 */
export function CoreManagement({
  snapshot,
  coreInfo,
  onSwitchCore,
  switching,
  onOpenDiagnostics,
}: {
  snapshot: SnapshotDto | null;
  coreInfo: CoreInfoDto | null;
  onSwitchCore: (target: "mihomo" | "clash-rs") => void;
  switching: boolean;
  onOpenDiagnostics: () => void;
}) {
  const { t } = useI18n();
  const status = snapshot?.status ?? null;
  const active = coreInfo?.coreKind || status?.coreKind || "";
  const isFork = active === "clash-rs";
  const rollbackNotice = status?.lastError || "";

  // v5.0 routing-rules card: the rule set is read through `read_rules` (config file + renderer verdict) and
  // re-read after a reload, so the button shows what the core actually loaded instead of a hopeful message.
  const [rules, setRules] = useState<RulesDto | null>(null);
  const [rulesOpen, setRulesOpen] = useState(false);
  const [rulesError, setRulesError] = useState("");
  const [reload, setReload] = useState<ReloadReportDto | null>(null);
  const [reloading, setReloading] = useState(false);

  useEffect(() => {
    let alive = true;
    void ipc
      .readRules()
      .then((next) => {
        if (alive) setRules(next);
      })
      .catch((err: unknown) => {
        if (alive) setRulesError(String(err));
      });
    return () => {
      alive = false;
    };
  }, []);

  const reloadRules = () => {
    setReloading(true);
    setRulesError("");
    void ipc
      .reloadConfigs()
      .then(async (report) => {
        setReload(report);
        setRules(await ipc.readRules());
      })
      .catch((err: unknown) => setRulesError(String(err)))
      .finally(() => setReloading(false));
  };

  const ruleList = rules?.rules ?? [];
  const shownRules = rulesOpen ? ruleList : ruleList.slice(0, RULE_PREVIEW);

  const fingerprintRows = [
    {
      name: "process",
      expected: coreInfo?.expectedProcess || "—",
      actual: coreInfo?.processRunning ? coreInfo.processName || "—" : "—",
      ok: !coreInfo?.processRunning || coreInfo.processName === coreInfo.expectedProcess,
    },
    {
      name: "adapter",
      expected: coreInfo?.tunAdapter || "—",
      actual: coreInfo?.adapterPresent ? coreInfo.tunAdapter : "—",
      ok: Boolean(coreInfo?.adapterPresent),
    },
    {
      name: "fake-ip",
      expected: coreInfo?.fakeIpPool || "—",
      actual: coreInfo?.fakeIpPool || "—",
      ok: Boolean(coreInfo?.fakeIpPool),
    },
  ];

  return (
    <div className="mx-auto max-w-[820px]">
      <section className="card mb-5">
        <div className="flex flex-wrap items-baseline justify-between gap-2">
          <SectionLabel>{t("zone.core.title")}</SectionLabel>
          <span className="text-[11px] text-faint">{t("zone.core.subtitle")}</span>
        </div>
        <div className="mt-2 grid gap-3 px-2 text-[12.5px] sm:grid-cols-3">
          <Field label={t("zone.core.title")} value={active || "—"} note={coreInfo?.version || ""} />
          <Field
            label={t("zone.core.controller")}
            value={coreInfo?.controllerOk ? "ok" : "—"}
            note={`tun.enable=${coreInfo ? String(coreInfo.tunEnable) : "unknown"}`}
          />
          <Field
            label="config.generated.yaml"
            value={coreInfo?.configGenerated ? "present" : "absent"}
            note={coreInfo?.tunAdapter || ""}
          />
        </div>
      </section>

      <section className="card mb-5">
        <SectionLabel>{t("zone.core.switch")}</SectionLabel>
        <div className="mt-2 flex flex-wrap items-center gap-2 px-2">
          <GhostButton
            onClick={() => onSwitchCore("mihomo")}
            disabled={switching || !active || active === "mihomo"}
          >
            {switching ? t("zone.core.switching") : t("zone.core.rollbackMihomo")}
          </GhostButton>
          <GhostButton
            onClick={() => onSwitchCore("clash-rs")}
            disabled={switching || !active || active === "clash-rs"}
          >
            {switching ? t("zone.core.switching") : t("zone.core.rollbackFork")}
          </GhostButton>
          <span className="ml-auto text-[11px] text-faint">
            {isFork ? "clash-rs" : "mihomo"}
          </span>
        </div>
        <div className="px-2 pt-2 text-[11px] leading-relaxed text-faint">{t("zone.core.rollbackNotice")}</div>
        {rollbackNotice ? (
          <div className="px-2 pt-1 text-[11.5px] leading-relaxed text-warn">{rollbackNotice}</div>
        ) : null}
      </section>

      <section className="card mb-5">
        <SectionLabel>{t("zone.core.fingerprint")}</SectionLabel>
        <div className="mt-1 border-t border-[var(--stroke)] pt-1">
          {fingerprintRows.map((row) => (
            <div
              key={row.name}
              data-fingerprint={row.name}
              className="flex flex-wrap items-center gap-x-3 gap-y-1 border-b border-[var(--stroke)]/60 px-2 py-2 text-[12px] last:border-b-0"
            >
              <Dot tone={row.ok ? "ok" : "warn"} size={6} />
              <span className="w-[100px] shrink-0 font-mono text-[11.5px] text-ink">{row.name}</span>
              <span className="w-[220px] shrink-0 truncate text-muted" title={row.expected}>
                {t("zone.core.expected")}: {row.expected}
              </span>
              <span className="min-w-[180px] flex-1 truncate text-muted" title={row.actual}>
                {t("zone.core.actual")}: {row.actual}
              </span>
              <Tag tone={row.ok ? "ok" : "warn"}>{row.ok ? "match" : "check"}</Tag>
            </div>
          ))}
        </div>
        <div className="px-2 pt-1 text-[11px] leading-relaxed text-faint">{t("zone.checklist.projection")}</div>
      </section>

      <section className="card mb-5">
        <div className="flex flex-wrap items-baseline justify-between gap-2">
          <SectionLabel>{t("zone.core.rules")}</SectionLabel>
          <span className="text-[11px] text-faint">
            {t("zone.core.rulesPreset")}: {rules?.preset || "—"} · {t("zone.core.rulesCount", { n: ruleList.length })}
            {" / "}
            {rules?.maxRules ?? "—"}
          </span>
        </div>
        {ruleList.length === 0 ? (
          <div className="px-2 pt-1 text-[11.5px] leading-relaxed text-faint">{t("zone.core.rulesEmpty")}</div>
        ) : (
          <div className="mt-1 border-t border-[var(--stroke)] pt-1">
            {shownRules.map((rule, index) => (
              <div
                key={`${rule.kind}-${rule.value}-${index}`}
                data-rule-row={rule.kind}
                className="flex flex-wrap items-center gap-x-2 gap-y-1 border-b border-[var(--stroke)]/60 px-2 py-1.5 font-mono text-[11.5px] last:border-b-0"
              >
                <span className="text-faint">{rule.kind}</span>
                <span className="min-w-0 flex-1 truncate text-ink" title={rule.value}>
                  {rule.value}
                </span>
                <span className="text-muted">→ {rule.action}</span>
                {rule.supported ? null : <Tag tone="warn">{t("zone.core.rulesUnsupported")}</Tag>}
              </div>
            ))}
            {ruleList.length > RULE_PREVIEW ? (
              <div className="px-2 py-1.5">
                <GhostButton onClick={() => setRulesOpen((open) => !open)}>
                  {rulesOpen ? t("zone.core.rulesCollapse", { n: RULE_PREVIEW }) : t("zone.core.rulesExpand")}
                </GhostButton>
              </div>
            ) : null}
          </div>
        )}
        <div className="flex flex-wrap items-center gap-2 px-2 pt-2">
          <GhostButton onClick={reloadRules} disabled={reloading || !rules?.present}>
            {reloading ? t("zone.core.rulesReloading") : t("zone.core.rulesReload")}
          </GhostButton>
          {reload ? (
            <span className="text-[11px] text-faint">
              {t("zone.core.rulesReadback")}: {reload.verified.join(" · ")} · {reload.checkedAt}
            </span>
          ) : null}
        </div>
        {rulesError ? (
          <div className="px-2 pt-1 text-[11.5px] leading-relaxed text-warn">{rulesError}</div>
        ) : null}
      </section>

      <section className="card">
        <div className="flex items-center gap-2 px-2 py-2">
          <span className="text-[11.5px] text-faint">{t("zone.core.diagEntry")}</span>
          <GhostButton onClick={onOpenDiagnostics}>{t("zone.openDiagnostics")}</GhostButton>
        </div>
      </section>
    </div>
  );
}

function Field({ label, value, note }: { label: string; value: string; note: string }) {
  return (
    <div className="min-w-0">
      <div className="text-[10.5px] uppercase tracking-[0.08em] text-faint">{label}</div>
      <div className="truncate font-medium text-ink" title={value}>{value}</div>
      {note ? <div className="truncate text-[10.5px] text-faint" title={note}>{note}</div> : null}
    </div>
  );
}
