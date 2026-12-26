import { useEffect, useState } from "react";
import type { ConfigDto } from "../lib/ipc";
import * as ipc from "../lib/ipc";
import { presetLabel, presetOptions } from "../lib/derive";
import { useI18n } from "../lib/i18n";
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
  }) => void;
  onReload: () => void;
  onDismissFeedback: () => void;
}

export function Settings({ config, actions }: { config: ConfigDto | null; actions: Actions }) {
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

  const proxyPolicies = [
    { id: "managed", label: t("set.managed") },
    { id: "respect-user", label: t("set.respectUser") },
  ];

  useEffect(() => {
    if (!config || dirty) return;
    setPreset(config.rulesPreset || "cn-direct");
    setProxyMode(config.proxyMode || "managed");
    setIpv6(config.ipv6);
    setDisableIpv6OnTun(config.disableIpv6OnTun);
    setHotspotCompat(config.hotspotCompat);
    setHotspotPort(String(config.hotspotProxyPort || 8899));
    setAutoClearProxy(config.autoClearResidualProxy);
    setAgentCompat(config.agentCompat);
    setAgentCompatText((config.agentCompatDomains ?? []).join("\n"));
    setRotateMb(String(config.logRotateMb ?? 10));
    setKeep(String(config.logKeep ?? 3));
  }, [config, dirty]);

  useEffect(() => {
    if (actions.busy === "") setDirty(false);
  }, [actions.busy, config]);

  const touch = () => setDirty(true);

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
    <div className="mx-auto max-w-[760px]">
      <div className="mb-4 text-[11px] leading-5 text-faint">
        {t("set.summary", {
          state: config?.present ? t("set.configLoaded") : t("set.configMissing"),
          port: config?.controllerPort ?? "—",
          adapter: config?.tunAdapter ?? "—",
          stack: config?.tunStack ?? "—",
        })}
      </div>

      {/*
        The language switch comes first: it is the only control on this page that changes what every other
        control is called, and it applies the moment it is clicked — no save, no reload.
      */}
      <section className="card mb-5">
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
          <SectionLabel>{t("set.preset")}</SectionLabel>
          <div className="mt-1 flex flex-wrap items-center gap-3">
            <Segmented
              value={preset}
              options={presetOptions(t)}
              onChange={(next) => {
                setPreset(next);
                touch();
              }}
            />
            <span className="text-[11.5px] text-faint">
              {t("set.current", { name: presetLabel(config?.rulesPreset ?? "", t) })}
            </span>
          </div>
        </div>

        <div className="set-group mb-0">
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
      </section>

      <section className="card mb-5">
        <SectionLabel>{t("set.agentCompat")}</SectionLabel>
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
              className={`${monoInputClass} mt-1 w-full resize-y`}
              placeholder={t("set.agentCompatPlaceholder")}
            />
            <div className="mt-1 text-[11px] text-faint">{t("set.agentCompatHonestNote")}</div>
            <ResolveCheck
              domains={agentCompatText.split("\n").map((entry) => entry.trim()).filter(Boolean)}
            />
          </div>
        </div>
      </section>

      <section className="card mb-5">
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
      </section>

      <section className="card mb-5">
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
      </section>

      <section className="card mb-5">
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
      </section>

      <section className="card mb-5">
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
      </section>

      <div className="flex flex-wrap items-center gap-1">
        <PrimaryButton
          onClick={() =>
            actions.onSaveSettings({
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
              agentCompatDomains: agentCompatText
                .split("\n")
                .map((line) => line.trim())
                .filter((line) => line.length > 0),
            })
          }
          disabled={actions.busy !== "" || !actions.ready}
          title={t("set.saveTitle")}
        >
          {actions.busy === "settings" ? t("common.saving") : t("common.save")}
        </PrimaryButton>
        <GhostButton onClick={actions.onReload} disabled={actions.busy !== "" || !actions.ready} title={t("set.reloadTitle")}>
          {actions.busy === "reload" ? t("set.reloading") : t("set.reload")}
        </GhostButton>
        {dirty ? <span className="ml-1 text-[11px] text-warn">{t("common.unsaved")}</span> : null}
      </div>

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
