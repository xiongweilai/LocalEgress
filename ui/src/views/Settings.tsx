import { useEffect, useState } from "react";
import type { ConfigDto } from "../lib/ipc";
import * as ipc from "../lib/ipc";
import { presetLabel, presets } from "../lib/derive";
import {
  Field,
  GhostButton,
  PrimaryButton,
  SectionLabel,
  Segmented,
  Toggle,
  monoInputClass,
} from "../components/Primitives";
import type { Feedback } from "../App";

interface Actions {
  feedback: Feedback | null;
  busy: string;
  onSaveSettings: (edit: {
    preset: string;
    proxyMode: string;
    ipv6: boolean;
    disableIpv6OnTun: boolean;
    hotspotCompat: boolean;
    hotspotProxyPort: number;
    logRotateMb: number;
    logKeep: number;
  }) => void;
  onReload: () => void;
}

const proxyPolicies: { id: string; label: string }[] = [
  { id: "managed", label: "Managed by this app" },
  { id: "respect-user", label: "Respect user settings" },
];

export function Settings({ config, actions }: { config: ConfigDto | null; actions: Actions }) {
  const [preset, setPreset] = useState("cn-direct");
  const [proxyMode, setProxyMode] = useState("managed");
  const [ipv6, setIpv6] = useState(false);
  const [disableIpv6OnTun, setDisableIpv6OnTun] = useState(true);
  const [hotspotCompat, setHotspotCompat] = useState(false);
  const [hotspotPort, setHotspotPort] = useState("8899");
  const [rotateMb, setRotateMb] = useState("10");
  const [keep, setKeep] = useState("3");
  const [dirty, setDirty] = useState(false);

  useEffect(() => {
    if (!config || dirty) return;
    setPreset(config.rulesPreset || "cn-direct");
    setProxyMode(config.proxyMode || "managed");
    setIpv6(config.ipv6);
    setDisableIpv6OnTun(config.disableIpv6OnTun);
    setHotspotCompat(config.hotspotCompat);
    setHotspotPort(String(config.hotspotProxyPort || 8899));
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
      setAutostartNote(
        actual
          ? "Task “LocalEgress-Gui-Autostart” is registered (ONLOGON, HIGHEST) and was read back"
          : "Task “LocalEgress-Gui-Autostart” is gone: the window will not start at logon",
      );
    } catch (err) {
      setAutostartNote(ipc.errorText(err));
    } finally {
      setAutostartBusy(false);
    }
  };

  return (
    <div className="max-w-[600px]">
      <div className="mb-2 text-[11px] leading-5 text-faint">
        Config file {config?.present ? "loaded" : "missing"} · controller port {config?.controllerPort ?? "—"} ·
        TUN {config?.tunAdapter ?? "—"} ({config?.tunStack ?? "—"})
      </div>

      <SectionLabel>Preset</SectionLabel>
      <div className="mt-1 flex items-center gap-3">
        <Segmented
          value={preset}
          options={presets}
          onChange={(next) => {
            setPreset(next);
            touch();
          }}
        />
        <span className="text-[11.5px] text-faint">current {presetLabel(config?.rulesPreset ?? "")}</span>
      </div>

      <div className="mt-3">
        <SectionLabel>System proxy policy</SectionLabel>
        <div className="mt-1 flex items-center gap-3">
          <Segmented
            value={proxyMode === "respect-user" ? "respect-user" : "managed"}
            options={proxyPolicies}
            onChange={(next) => {
              setProxyMode(next);
              touch();
            }}
          />
          <span className="text-[11.5px] text-faint">Written to the config; the service applies WinINET, the window does not</span>
        </div>
      </div>

      <div className="mt-3">
        <SectionLabel>Startup</SectionLabel>
        <div className="flex items-start justify-between gap-6 py-[3px]">
          <div className="min-w-0">
            <div className="text-[12.5px] text-ink">下次登录时以管理员身份自动运行</div>
            <div className="text-[11px] text-faint">
              a Task Scheduler task (ONLOGON, run level HIGHEST) whose action is this LocalEgress.Gui.exe
            </div>
          </div>
          <div className="flex shrink-0 items-center gap-2 pt-1">
            {autostart === null ? <span className="text-[11px] text-faint">reading…</span> : null}
            <Toggle
              checked={autostart ?? false}
              onChange={(next) => void onToggleAutostart(next)}
              disabled={autostart === null || autostartBusy}
              label="下次登录时以管理员身份自动运行"
            />
          </div>
        </div>
        {autostartNote ? (
          <div className="mt-1 text-[11px] leading-5 text-faint">{autostartNote}</div>
        ) : null}
      </div>

      <div className="mt-3">
        <SectionLabel>IPv6</SectionLabel>
        <Row
          title="Let mihomo handle IPv6"
          note="when off, the rendered YAML sets ipv6=false"
          checked={ipv6}
          onChange={(next) => {
            setIpv6(next);
            touch();
          }}
        />
        <Row
          title="Disable IPv6 on the TUN adapter"
          note="the TUN adapter loads no IPv6 address, so dual-stack cannot fall back to direct"
          checked={disableIpv6OnTun}
          onChange={(next) => {
            setDisableIpv6OnTun(next);
            touch();
          }}
        />
      </div>

      <div className="mt-3">
        <SectionLabel>Hotspot compatibility</SectionLabel>
        <Row
          title="Enable hotspot compatibility"
          note="allow inbound to the hotspot proxy on 192.168.137.0/24"
          checked={hotspotCompat}
          onChange={(next) => {
            setHotspotCompat(next);
            touch();
          }}
        />
        <div className="mt-1 flex items-center gap-3">
          <span className="w-[168px] shrink-0 text-[12.5px] leading-5 text-ink">Hotspot proxy port</span>
          <input
            value={hotspotPort}
            onChange={(event) => {
              setHotspotPort(event.target.value);
              touch();
            }}
            className={`${monoInputClass} max-w-[120px]`}
            inputMode="numeric"
          />
          <span className="shrink-0 whitespace-nowrap text-[11px] text-faint">Bound to 192.168.137.1</span>
        </div>
      </div>

      <div className="mt-3">
        <SectionLabel>Logs</SectionLabel>
        <div className="mt-1 grid grid-cols-[160px_160px] gap-8">
          <Field label="Max size per log" hint="MB · 0 falls back to 10">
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
          <Field label="Files kept" hint="1–20">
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
      </div>

      <div className="mt-4 flex flex-wrap items-center gap-1">
        <PrimaryButton
          onClick={() =>
            actions.onSaveSettings({
              preset,
              proxyMode,
              ipv6,
              disableIpv6OnTun,
              hotspotCompat,
              hotspotProxyPort: Number(hotspotPort),
              logRotateMb: Number(rotateMb),
              logKeep: Number(keep),
            })
          }
          disabled={actions.busy !== ""}
          title="Validate → atomic write → verify the fields the controller can verify"
        >
          {actions.busy === "settings" ? "saving…" : "Save and apply"}
        </PrimaryButton>
        <GhostButton onClick={actions.onReload} disabled={actions.busy !== ""} title="Reload after the service re-renders the YAML, then verify interface-name">
          {actions.busy === "reload" ? "reloading…" : "Reload rendered config"}
        </GhostButton>
        {dirty ? <span className="ml-1 text-[11px] text-warn">unsaved</span> : null}
      </div>

      {actions.feedback ? (
        <div className="mt-3 flex items-start gap-2">
          <span
            className={[
              "mt-[6px] inline-block h-[6px] w-[6px] shrink-0 rounded-full",
              actions.feedback.tone === "ok"
                ? "bg-ok"
                : actions.feedback.tone === "bad"
                  ? "bg-bad"
                  : "bg-warn",
            ].join(" ")}
          />
          <span className="text-[11.5px] leading-5 text-muted" title={actions.feedback.detail ?? actions.feedback.text}>
            {actions.feedback.text}
          </span>
        </div>
      ) : null}
    </div>
  );
}

function Row({
  title,
  note,
  checked,
  onChange,
}: {
  title: string;
  note: string;
  checked: boolean;
  onChange: (next: boolean) => void;
}) {
  return (
    <div className="flex items-start justify-between gap-6 py-[3px]">
      <div className="min-w-0">
        <div className="text-[12.5px] text-ink">{title}</div>
        <div className="text-[11px] text-faint">{note}</div>
      </div>
      <div className="pt-1">
        <Toggle checked={checked} onChange={onChange} label={title} />
      </div>
    </div>
  );
}
