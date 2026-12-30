import { useEffect, useState } from "react";
import type { ConfigDto, CoreInfoDto } from "../lib/ipc";
import * as ipc from "../lib/ipc";
import { useI18n } from "../lib/i18n";
import {
  shouldSeedDraft,
  compatDomainList,
  parseCompatDomains,
  filterCustomCompatDomains,
  BUILTIN_AGENT_COMPAT_DOMAINS,
} from "../lib/derive";
import {
  Field,
  GhostButton,
  PrimaryButton,
  SectionLabel,
  Segmented,
  Toggle,
  monoInputClass,
} from "../components/Primitives";
import { FeedbackBar } from "../components/FeedbackBar";
import { ResolveCheck } from "../components/ResolveCheck";
import type { Feedback } from "../App";

interface Actions {
  feedback: Feedback | null;
  busy: string;
  /** First snapshot + config have landed; commit actions may be enabled. */
  ready: boolean;
  onSaveSettings: (edit: {
    preset: string;
    proxyMode: string;
    ipv6: boolean;
    disableIpv6OnTun: boolean;
    hotspotCompat: boolean;
    hotspotProxyPort: number;
    autoClearResidualProxy: boolean;
    logRotateMb: number;
    logKeep: number;
    agentCompat: boolean;
    agentCompatDomains: string[];
    autoPatch?: boolean;
    auditEnabled?: boolean;
    auditMaxAgeS?: number;
    auditDebounceS?: number;
  }) => Promise<boolean>;
  onReload: () => void;
  onDismissFeedback: () => void;
  onOpenDiagnostics: () => void;
}

/**
 * H2 设置区 — upstream, agent compatibility (17 built-ins read-only + custom additions), patch policy,
 * check trigger & expiry. The dual-core switch entry moved to 核心管理区 (H2/H3); draft transaction
 * semantics (`shouldSeedDraft`, dirty, all-or-nothing save) are unchanged from 2.3.x.
 */
export function SettingsZone({ config, actions }: { config: ConfigDto | null; actions: Actions }) {
  const { t, lang, setLang } = useI18n();
  const [preset, setPreset] = useState("cn-direct");
  const [proxyMode, setProxyMode] = useState("managed");
  const [ipv6, setIpv6] = useState(false);
  const [disableIpv6OnTun, setDisableIpv6OnTun] = useState(true);
  const [hotspotCompat, setHotspotCompat] = useState(false);
  const [hotspotPort, setHotspotPort] = useState("8899");
  const [autoClearProxy, setAutoClearProxy] = useState(true);
  const [agentCompat, setAgentCompat] = useState(false);
  const [agentCompatText, setAgentCompatText] = useState("");
  const [rotateMb, setRotateMb] = useState("10");
  const [keep, setKeep] = useState("3");
  const [dirty, setDirty] = useState(false);
  const [autoPatch, setAutoPatch] = useState(false);
  const [auditEnabled, setAuditEnabled] = useState(true);
  const [auditMaxAge, setAuditMaxAge] = useState("1800");
  const [auditDebounce, setAuditDebounce] = useState("30");
  const [advancedOpen, setAdvancedOpen] = useState(false);
  const [builtinOpen, setBuiltinOpen] = useState(false);
  /**
   * The core the service actually runs, read from `read_core_info` (generated YAML + status.json) instead of
   * the config file: after a core switch the old pair (Meta / gvisor from the mihomo era) is no longer what
   * is on the machine, so the header must not repeat it.
   */
  const [coreInfo, setCoreInfo] = useState<CoreInfoDto | null>(null);

  useEffect(() => {
    let alive = true;
    void ipc
      .readCoreInfo()
      .then((info) => {
        if (alive) setCoreInfo(info);
      })
      .catch(() => {
        // A missing core reading is not an error to shout about: the header falls back to "TUN" with no name.
        if (alive) setCoreInfo(null);
      });
    return () => {
      alive = false;
    };
  }, []);

  const runningCore = coreInfo?.coreKind?.trim() || config?.coreKind?.trim() || "";
  const runningAdapter = coreInfo?.tunAdapter?.trim() || "";
  // The stack only exists for mihomo (`gvisor` / `system`); reading it off a clash-rs build is what printed
  // "TUN Meta (gvisor)" over a fork that has neither a Meta adapter nor a gvisor stack.
  const runningStack = runningCore === "mihomo" ? config?.tunStack?.trim() || "" : "";

  const proxyPolicies = [
    { id: "managed", label: t("set.managed") },
    { id: "respect-user", label: t("set.respectUser") },
  ];

  useEffect(() => {
    if (!shouldSeedDraft(config, dirty)) return;
    if (!config) return;
    setPreset(config.rulesPreset || "cn-direct");
    setProxyMode(config.proxyMode || "managed");
    setIpv6(config.ipv6);
    setDisableIpv6OnTun(config.disableIpv6OnTun);
    setHotspotCompat(config.hotspotCompat);
    setHotspotPort(String(config.hotspotProxyPort || 8899));
    setAutoClearProxy(config.autoClearResidualProxy);
    setAgentCompat(config.agentCompat);
    setAgentCompatText(filterCustomCompatDomains(config.agentCompatDomains).join("\n"));
    setRotateMb(String(config.logRotateMb ?? 10));
    setKeep(String(config.logKeep ?? 3));
    setAutoPatch(config.autoPatch);
    setAuditEnabled(config.auditEnabled);
    setAuditMaxAge(String(config.auditMaxAgeS));
    setAuditDebounce(String(config.auditDebounceS));
  }, [config, dirty]);

  // Discard unsaved edits: drop the draft back to the latest config. The seed effect above re-seeds once
  // `dirty` goes back to false, so a polled config never overwrites an in-progress edit on its own.
  const touch = () => setDirty(true);
  const discard = () => setDirty(false);

  const savedAgentCompat = config?.agentCompat ?? true;
  const savedCustomDomains = filterCustomCompatDomains(config?.agentCompatDomains ?? []).join("\n");
  const customChanged = agentCompatText !== savedCustomDomains;
  const [recheckNote, setRecheckNote] = useState("");
  // Multi-separator paste: newlines, commas, semicolons or whitespace; normalized, de-duplicated, and
  // built-ins stripped so the saved custom list never duplicates the fixed built-in set.
  const agentCompatDomains = filterCustomCompatDomains(parseCompatDomains(agentCompatText));

  const onSave = async () => {
    const ok = await actions.onSaveSettings({
      preset,
      proxyMode,
      ipv6,
      disableIpv6OnTun,
      hotspotCompat,
      hotspotProxyPort: Number(hotspotPort),
      autoClearResidualProxy: autoClearProxy,
      logRotateMb: Number(rotateMb),
      logKeep: Number(keep),
      agentCompat,
      agentCompatDomains,
      autoPatch,
      auditEnabled,
      auditMaxAgeS: Number(auditMaxAge),
      auditDebounceS: Number(auditDebounce),
    });
    if (!ok) return;
    setDirty(false);
    // H4: stale fake-ip answers can survive the config reload; flush the OS DNS cache and request a
    // fresh check so the old report is never passed off as the new compat state.
    if (agentCompat !== savedAgentCompat || customChanged) {
      void ipc.flushDnsCache().catch(() => {});
      void ipc.requestAudit().catch(() => {});
      setRecheckNote(t("zone.settings.recheckNotice"));
    }
  };

  // The admin logon switch, whose state lives in Task Scheduler and never in the config file: opening this
  // view is the one moment `schtasks.exe` is asked, and a change is re-read before it is shown.
  const [autostart, setAutostart] = useState<boolean | null>(null);
  const [autostartBusy, setAutostartBusy] = useState(false);
  const [autostartNote, setAutostartNote] = useState("");

  useEffect(() => {
    let alive = true;
    void ipc
      .getAdminAutostart()
      .then((enabled) => {
        if (alive) setAutostart(enabled);
      })
      .catch((err) => {
        if (alive) {
          setAutostart(false);
          setAutostartNote(ipc.errorText(err));
        }
      });
    return () => {
      alive = false;
    };
  }, []);

  const onToggleAutostart = async (next: boolean) => {
    setAutostartBusy(true);
    setAutostartNote("");
    try {
      const actual = await ipc.setAdminAutostart(next);
      setAutostart(actual);
      setAutostartNote(actual ? t("set.autostartOn") : t("set.autostartOff"));
    } catch (err) {
      setAutostartNote(ipc.errorText(err));
    } finally {
      setAutostartBusy(false);
    }
  };

  return (
    <div className="mx-auto max-w-[760px] pb-24">
      <div className="mb-4 text-[11px] leading-5 text-faint">
        {t("set.summary", {
          state: config?.present ? t("set.configLoaded") : t("set.configMissing"),
          port: config?.controllerPort ?? "—",
          core: runningCore || "—",
        })}
        {` · TUN${runningAdapter ? ` ${runningAdapter}` : ""}${runningStack ? ` (${runningStack})` : ""}`}
      </div>

      {/* Common: the settings most people touch, kept to one screen. */}
      <section className="card mb-5">
        <div className="flex items-center gap-2 px-2 pb-2">
          <span className="text-[11.5px] text-faint">{t("zone.diag.upstream")}</span>
          <GhostButton onClick={actions.onOpenDiagnostics}>{t("zone.openDiagnostics")}</GhostButton>
        </div>
        {recheckNote ? <div className="px-2 pb-2 text-[11.5px] text-ok">{recheckNote}</div> : null}
        <div className="set-group">
          <SectionLabel>{t("set.language")}</SectionLabel>
          <Segmented
            value={lang}
            options={[
              { id: "zh-CN", label: t("set.langZh") },
              { id: "en", label: t("set.langEn") },
            ]}
            onChange={(next) => setLang(next === "en" ? "en" : "zh-CN")}
          />
        </div>

        <div className="set-group">
          <SectionLabel>{t("set.systemProxy")}</SectionLabel>
          <div className="mt-1 flex flex-wrap items-center gap-3">
            <Segmented
              value={proxyMode === "respect-user" ? "respect-user" : "managed"}
              options={proxyPolicies}
              onChange={(next) => {
                setProxyMode(next);
                touch();
              }}
            />
            <span className="text-[11.5px] text-faint">{t("set.systemProxyNote")}</span>
          </div>
          <div className="mt-2">
            <Row
              title={t("set.autoClearProxy")}
              note={t("set.autoClearProxyNote")}
              checked={autoClearProxy}
              disabled={!actions.ready}
              onChange={(next) => {
                setAutoClearProxy(next);
                touch();
              }}
            />
          </div>
        </div>

        <div className="set-group mb-0">
          <SectionLabel>{t("set.startup")}</SectionLabel>
          <div className="kv-row mt-1">
            <div className="min-w-0">
              <div className="text-[12.5px] text-ink">{t("set.autostart")}</div>
              <div className="text-[11px] text-faint">{t("set.autostartNote")}</div>
            </div>
            <div className="flex shrink-0 items-center gap-2 pt-1">
              {autostart === null ? <span className="text-[11px] text-faint">{t("set.reading")}</span> : null}
              <Toggle
                checked={autostart ?? false}
                onChange={(next) => void onToggleAutostart(next)}
                disabled={autostart === null || autostartBusy}
                label={t("set.autostart")}
              />
            </div>
          </div>
          {autostartNote ? <div className="mt-1 text-[11px] leading-5 text-faint">{autostartNote}</div> : null}
        </div>
      </section>

      <section className="card mb-5">
        <SectionLabel>{t("set.agentCompat")}</SectionLabel>
        <div className="mt-1 text-[11px] text-faint">
          {t("zone.settings.impact")}: p7（compat 开 → AI 域名真实地址；compat 关 → 100.99/fd99 假段 leak）
        </div>
        <div className="mt-1">
          <Row
            title={t("set.agentCompatEnable")}
            note={t("set.agentCompatNote")}
            checked={agentCompat}
            disabled={!actions.ready}
            onChange={(next) => {
              setAgentCompat(next);
              touch();
            }}
          />
          <div className="mt-2">
            <ResolveCheck domains={compatDomainList(agentCompatDomains)} />
            <button
              type="button"
              onClick={() => setBuiltinOpen((v) => !v)}
              aria-expanded={builtinOpen}
              className="mt-2 flex w-full items-center justify-between gap-3 text-[11.5px] text-faint hover:text-ink"
            >
              <span>{t("set.builtinSummary", { n: BUILTIN_AGENT_COMPAT_DOMAINS.length })}</span>
              <span className="shrink-0">
                {builtinOpen ? t("set.builtinHide") : t("set.builtinView")} {builtinOpen ? "▾" : "▸"}
              </span>
            </button>
            {builtinOpen ? (
              <div className="mt-2 flex flex-wrap gap-1.5">
                {BUILTIN_AGENT_COMPAT_DOMAINS.map((domain) => (
                  <span
                    key={domain}
                    className="inline-flex items-center rounded-md bg-[var(--clay-soft)] px-2 py-1 font-mono text-[11px] text-ink"
                  >
                    {domain}
                  </span>
                ))}
              </div>
            ) : null}
            <div className="mt-1">
              <div className="text-[11px] text-faint">{t("set.agentCompatDomains")}</div>
              <textarea
                value={agentCompatText}
                disabled={!agentCompat}
                rows={4}
                spellCheck={false}
                onChange={(event) => {
                  setAgentCompatText(event.target.value);
                  touch();
                }}
                className={`${monoInputClass} mt-1 w-full resize-y min-h-[96px] px-2 py-2 leading-5`}
                placeholder={t("set.agentCompatPlaceholder")}
              />
            </div>
          </div>
        </div>
      </section>

      {/* Advanced: rarely touched, collapsed by default to keep the common area one screen. */}
      <section className="card mb-5">
        <button
          type="button"
          onClick={() => setAdvancedOpen((value) => !value)}
          aria-expanded={advancedOpen}
          className="flex w-full items-center justify-between"
        >
          <SectionLabel>{t("set.advancedTitle")}</SectionLabel>
          <span className="text-[11px] text-faint">{advancedOpen ? "▾" : "▸"}</span>
        </button>
        {advancedOpen ? (
          <div className="mt-3">
            <div className="set-group">
              <SectionLabel>{t("set.ipv6")}</SectionLabel>
              <div className="mt-1">
                <Row
                  title={t("set.ipv6Mihomo")}
                  note={t("set.ipv6MihomoNote")}
                  checked={ipv6}
                  disabled={!actions.ready}
                  onChange={(next) => {
                    setIpv6(next);
                    touch();
                  }}
                />
                <Row
                  title={t("set.ipv6Tun")}
                  note={t("set.ipv6TunNote")}
                  checked={disableIpv6OnTun}
                  disabled={!actions.ready}
                  onChange={(next) => {
                    setDisableIpv6OnTun(next);
                    touch();
                  }}
                />
              </div>
            </div>

            <div className="set-group">
              <SectionLabel>{t("set.hotspot")}</SectionLabel>
              <div className="mt-1">
                <Row
                  title={t("set.hotspotEnable")}
                  note={t("set.hotspotNote")}
                  checked={hotspotCompat}
                  disabled={!actions.ready}
                  onChange={(next) => {
                    setHotspotCompat(next);
                    touch();
                  }}
                />
                <div className="mt-1 flex items-center gap-3 py-[3px]">
                  <span className="w-[168px] shrink-0 text-[12.5px] leading-5 text-ink">{t("set.hotspotPort")}</span>
                  <input
                    value={hotspotPort}
                    onChange={(event) => {
                      setHotspotPort(event.target.value);
                      touch();
                    }}
                    className={`${monoInputClass} max-w-[120px]`}
                    inputMode="numeric"
                  />
                  <span className="shrink-0 whitespace-nowrap text-[11px] text-faint">{t("set.hotspotBound")}</span>
                </div>
              </div>
            </div>

            <div className="set-group mb-4">
              <SectionLabel>{t("zone.settings.patchPolicy")}</SectionLabel>
              <div className="mt-1">
                <Row
                  title={t("zone.settings.patchAuto")}
                  note={`${t("zone.settings.patchAutoNote")} · ${t("zone.settings.impact")}: j4.1(p2) / j4.3(p6)`}
                  checked={autoPatch}
                  disabled={!actions.ready}
                  onChange={(next) => {
                    setAutoPatch(next);
                    touch();
                  }}
                />
                <div className="text-[11px] text-faint">{t("zone.settings.killAlwaysAsk")}</div>
              </div>
            </div>

            <div className="set-group mb-4">
              <SectionLabel>{t("zone.settings.checkTrigger")}</SectionLabel>
              <div className="mt-1">
                <Row
                  title={t("zone.settings.auditEnable")}
                  note={`${t("zone.settings.impact")}: p1–p7 / passed / passed-with-untested`}
                  checked={auditEnabled}
                  disabled={!actions.ready}
                  onChange={(next) => {
                    setAuditEnabled(next);
                    touch();
                  }}
                />
                <div className="mt-1 flex flex-wrap items-center gap-3 py-[3px]">
                  <Field label={t("zone.settings.auditMaxAge")} hint="expired → 过期降级">
                    <input
                      value={auditMaxAge}
                      onChange={(event) => {
                        setAuditMaxAge(event.target.value);
                        touch();
                      }}
                      className={`${monoInputClass} max-w-[110px]`}
                      inputMode="numeric"
                    />
                  </Field>
                  <Field label={t("zone.settings.auditDebounce")} hint="debounce">
                    <input
                      value={auditDebounce}
                      onChange={(event) => {
                        setAuditDebounce(event.target.value);
                        touch();
                      }}
                      className={`${monoInputClass} max-w-[110px]`}
                      inputMode="numeric"
                    />
                  </Field>
                </div>
              </div>
            </div>

            <div className="set-group mb-0">
              <SectionLabel>{t("set.logs")}</SectionLabel>
              <div className="mt-1 grid grid-cols-[160px_160px] gap-8">
                <Field label={t("set.logSize")} hint={t("set.logSizeHint")}>
                  <input
                    value={rotateMb}
                    onChange={(event) => {
                      setRotateMb(event.target.value);
                      touch();
                    }}
                    className={monoInputClass}
                    inputMode="numeric"
                  />
                </Field>
                <Field label={t("set.logKeep")} hint={t("set.logKeepHint")}>
                  <input
                    value={keep}
                    onChange={(event) => {
                      setKeep(event.target.value);
                      touch();
                    }}
                    className={monoInputClass}
                    inputMode="numeric"
                  />
                </Field>
              </div>
              <div className="mt-3">
                <GhostButton onClick={actions.onReload} disabled={actions.busy !== "" || !actions.ready} title={t("set.reloadTitle")}>
                  {actions.busy === "reload" ? t("set.reloading") : t("set.reload")}
                </GhostButton>
              </div>
            </div>
          </div>
        ) : null}
      </section>

      {/* Floating save bar: once a draft exists, the save action stays reachable at the viewport bottom,
          instead of requiring a scroll to the end of the page. */}
      {dirty ? (
        <div className="fixed bottom-4 left-1/2 z-40 flex -translate-x-1/2 flex-wrap items-center gap-2 rounded-2xl border border-line bg-card px-4 py-2.5 shadow-lg">
          <span className="mr-1 whitespace-nowrap text-[11.5px] text-warn">{t("set.unsavedBar")}</span>
          <GhostButton onClick={discard} disabled={actions.busy !== ""} title={t("set.discardTitle")}>
            {t("common.cancel")}
          </GhostButton>
          <PrimaryButton
            onClick={() => void onSave()}
            disabled={actions.busy !== "" || !actions.ready}
            title={t("set.saveTitle")}
          >
            {actions.busy === "settings" ? t("common.saving") : t("set.saveApply")}
          </PrimaryButton>
        </div>
      ) : null}

      <FeedbackBar feedback={actions.feedback} onDismiss={actions.onDismissFeedback} />
    </div>
  );
}

function Row({
  title,
  note,
  checked,
  disabled,
  onChange,
}: {
  title: string;
  note: string;
  checked: boolean;
  disabled?: boolean;
  onChange: (next: boolean) => void;
}) {
  return (
    <div className="flex items-start justify-between gap-6 py-[3px]">
      <div className="min-w-0">
        <div className="text-[12.5px] text-ink">{title}</div>
        <div className="text-[11px] text-faint">{note}</div>
      </div>
      <div className="pt-1">
        <Toggle checked={checked} onChange={onChange} label={title} disabled={disabled} />
      </div>
    </div>
  );
}
