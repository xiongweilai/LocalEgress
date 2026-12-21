import { useEffect, useMemo, useState } from "react";
import type {
  ConfigDto,
  EndpointTestDto,
  ListenerDto,
  LocalProxyDto,
  SnapshotDto,
} from "../lib/ipc";
import { detectLocalProxies, errorText, testUpstream } from "../lib/ipc";
import { formatMillis } from "../lib/derive";
import { useI18n } from "../lib/i18n";
import type { Translate } from "../lib/i18n";
import {
  Field,
  GhostButton,
  PrimaryButton,
  SectionLabel,
  Segmented,
  Tag,
  Toggle,
  monoInputClass,
} from "../components/Primitives";
import type { Feedback } from "../App";

interface Actions {
  feedback: Feedback | null;
  busy: string;
  onSaveUpstream: (edit: {
    kind: string;
    host: string;
    port: number;
    fallbacks: string[];
    autoDetect: boolean;
  }) => void;
}

/** The three ports the contract pins, labelled in the current language. */
function pinLabel(port: number, t: Translate): string {
  if (port === 11808) return t("up.pinUpstream");
  if (port === 9090) return t("up.pinController");
  if (port === 8899) return t("up.pinHotspot");
  return "";
}

export function Upstream({
  config,
  listeners,
  snapshot,
  listenerError,
  actions,
}: {
  config: ConfigDto | null;
  listeners: ListenerDto[];
  snapshot: SnapshotDto | null;
  listenerError: string;
  actions: Actions;
}) {
  const { t } = useI18n();
  const status = snapshot?.status;
  const [kind, setKind] = useState("socks5");
  const [host, setHost] = useState("127.0.0.1");
  const [port, setPort] = useState("11808");
  const [fallbackText, setFallbackText] = useState("");
  const [autoDetect, setAutoDetect] = useState(true);
  const [dirty, setDirty] = useState(false);
  const [proxies, setProxies] = useState<LocalProxyDto[] | null>(null);
  const [proxyError, setProxyError] = useState("");
  const [test, setTest] = useState<EndpointTestDto | null>(null);
  const [testError, setTestError] = useState("");
  const [testing, setTesting] = useState(false);

  // The form follows the file until the user types; after that it is theirs until a save re-seeds it.
  useEffect(() => {
    if (!config || dirty) return;
    setKind(config.upstreamKind || "socks5");
    setHost(config.upstreamHost || "127.0.0.1");
    setPort(String(config.upstreamPort || 11808));
    setFallbackText(config.fallbacks.join("\n"));
    setAutoDetect(config.autoDetect);
  }, [config, dirty]);

  useEffect(() => {
    if (actions.busy === "") setDirty(false);
  }, [actions.busy, config]);

  const fallbacks = useMemo(
    () =>
      fallbackText
        .split("\n")
        .map((line) => line.trim())
        .filter((line) => line.length > 0),
    [fallbackText],
  );

  const touch = () => setDirty(true);

  const detect = async () => {
    try {
      setProxies(await detectLocalProxies());
      setProxyError("");
    } catch (err) {
      setProxyError(errorText(err));
    }
  };

  const runTest = async () => {
    setTesting(true);
    try {
      setTest(await testUpstream(kind, host.trim(), Number(port)));
      setTestError("");
    } catch (err) {
      setTest(null);
      setTestError(errorText(err));
    } finally {
      setTesting(false);
    }
  };

  const apply = (item: LocalProxyDto) => {
    setHost(item.address);
    setPort(String(item.port));
    touch();
  };

  return (
    <div className="max-w-[760px]">
      <div className="flex items-baseline justify-between">
        <SectionLabel>{t("up.section")}</SectionLabel>
        <span className="text-[11px] tabular-nums text-faint">
          {status?.activeUpstream
            ? t("up.active", { name: status.activeUpstream })
            : status?.upstream
              ? t("up.online")
              : t("up.notCarrying")}
        </span>
      </div>

      <div className="mt-1 grid grid-cols-[132px_1fr_96px] gap-5">
        <Field label={t("up.protocol")}>
          <Segmented
            value={kind === "http" ? "http" : "socks5"}
            options={[
              { id: "socks5", label: "socks5" },
              { id: "http", label: "http" },
            ]}
            onChange={(next) => {
              setKind(next);
              touch();
            }}
          />
        </Field>
        <Field label={t("up.address")}>
          <input
            value={host}
            onChange={(event) => {
              setHost(event.target.value);
              touch();
            }}
            className={monoInputClass}
            spellCheck={false}
            placeholder="127.0.0.1"
          />
        </Field>
        <Field label={t("up.port")}>
          <input
            value={port}
            onChange={(event) => {
              setPort(event.target.value);
              touch();
            }}
            className={monoInputClass}
            inputMode="numeric"
            placeholder="11808"
          />
        </Field>
      </div>

      <div className="mt-5 grid grid-cols-[1fr_180px] gap-5">
        <Field
          label={t("up.fallbacks")}
          hint={t("common.entries", { n: fallbacks.length })}
        >
          <textarea
            value={fallbackText}
            onChange={(event) => {
              setFallbackText(event.target.value);
              touch();
            }}
            rows={2}
            spellCheck={false}
            placeholder={"socks5 1.2.3.4:1080"}
            className="w-full resize-none border-0 border-b border-[#E5E7EB] bg-transparent px-0 py-1.5 font-mono text-[12.5px] leading-5 text-ink outline-none transition-colors duration-150 ease-out placeholder:text-faint focus:border-ink"
          />
          <div className="mt-1 text-[10.5px] text-faint">{t("up.fallbackHint")}</div>
        </Field>
        <div>
          <div className="mb-1 text-[11px] tracking-[0.04em] text-faint">{t("up.autoSwitch")}</div>
          <div className="flex h-8 items-center gap-2.5">
            <Toggle
              checked={autoDetect}
              label={t("up.autoSwitchLabel")}
              onChange={(next) => {
                setAutoDetect(next);
                touch();
              }}
            />
            <span className="text-[12px] text-muted">
              {autoDetect ? t("up.failover") : t("up.off")}
            </span>
          </div>
        </div>
      </div>

      <div className="mt-5 flex flex-wrap items-center gap-1">
        <GhostButton onClick={() => void detect()} title={t("up.detectTitle")}>
          {t("up.detect")}
        </GhostButton>
        <GhostButton onClick={() => void runTest()} disabled={testing} title={t("up.testTitle")}>
          {testing ? t("up.testing") : t("up.test")}
        </GhostButton>
        <span className="mx-1 text-[11px] text-faint">|</span>
        <PrimaryButton
          onClick={() =>
            actions.onSaveUpstream({
              kind,
              host: host.trim(),
              port: Number(port),
              fallbacks,
              autoDetect,
            })
          }
          disabled={actions.busy !== ""}
          title={t("up.saveTitle")}
        >
          {actions.busy === "upstream" ? t("common.saving") : t("common.save")}
        </PrimaryButton>
        {dirty ? <span className="ml-1 text-[11px] text-warn">{t("common.unsaved")}</span> : null}
      </div>

      {test || testError ? (
        <div className="mt-2 pl-2 text-[11.5px] tabular-nums text-muted">
          {testError
            ? testError
            : test
              ? `${test.ok ? t("up.answered") : t("up.noReply")} · ${formatMillis(test.millis)} · ${test.detail}`
              : ""}
        </div>
      ) : null}

      {actions.feedback ? (
        <div className="mt-3 flex items-start gap-2">
          <span className="mt-[5px]">
            <Tag tone={actions.feedback.tone === "ok" ? "ok" : actions.feedback.tone}>
              {actions.feedback.tone === "ok"
                ? t("up.tagWritten")
                : actions.feedback.tone === "bad"
                  ? t("up.tagFailed")
                  : t("up.tagPending")}
            </Tag>
          </span>
          <span className="text-[11.5px] leading-5 text-muted" title={actions.feedback.detail ?? actions.feedback.text}>
            {actions.feedback.text}
          </span>
        </div>
      ) : null}

      <div className="mt-5">
        {proxyError ? (
          <div className="text-[11.5px] text-bad">{proxyError}</div>
        ) : proxies ? (
          proxies.length === 0 ? (
            <div className="text-[11.5px] text-faint">{t("up.noLocalProxy")}</div>
          ) : (
            <div className="flex flex-wrap items-center gap-x-1 gap-y-1">
              <span className="mr-1 text-[11px] text-faint">{t("up.localProxy")}</span>
              {proxies.map((item) => (
                <button
                  key={`${item.address}:${item.port}`}
                  type="button"
                  onClick={() => apply(item)}
                  title={`${item.process || t("up.unknownProcess")} · pid ${item.pid} · ${
                    item.kind === "proxy" ? t("up.proxyHint") : t("up.portHint")
                  }`}
                  className="reveal inline-flex h-7 items-center gap-1.5 px-2 text-[11.5px] tabular-nums text-muted hover:text-ink"
                >
                  <span>{item.port}</span>
                  <span className="text-[10.5px] text-faint">{item.process || "—"}</span>
                </button>
              ))}
            </div>
          )
        ) : null}
      </div>

      <div className="mt-9 flex items-baseline justify-between">
        <SectionLabel>{t("up.listeners")}</SectionLabel>
        <span className="text-[11px] tabular-nums text-faint">
          {t("common.entries", { n: listeners.length })}
        </span>
      </div>

      <div className="mt-2">
        <div className="grid grid-cols-[64px_1fr_64px_170px_84px] gap-3 px-2 pb-1.5 text-[11px] tracking-[0.04em] text-faint">
          <span>{t("up.colPort")}</span>
          <span>{t("up.colAddress")}</span>
          <span className="text-right">PID</span>
          <span>{t("up.colProcess")}</span>
          <span>{t("up.colTag")}</span>
        </div>
        {listeners.map((item, index) => (
          <div
            key={`${item.address}:${item.port}:${item.pid}:${index}`}
            className="reveal grid grid-cols-[64px_1fr_64px_170px_84px] items-center gap-3 px-2 py-1.5 text-[12.5px]"
          >
            <span className={`tabular-nums ${item.pinned ? "font-medium text-ink" : "text-muted"}`}>
              {item.port}
            </span>
            <span className="truncate tabular-nums text-muted" title={item.address}>
              {item.address}
            </span>
            <span className="text-right tabular-nums text-faint">{item.pid}</span>
            <span className="truncate text-muted" title={item.process}>
              {item.process || "—"}
            </span>
            <span className="flex items-center gap-1.5">
              {item.wildcard ? (
                <Tag tone="bad" title={t("up.wildcardTitle")}>
                  0.0.0.0
                </Tag>
              ) : item.pinned ? (
                <Tag tone="neutral">{pinLabel(item.port, t)}</Tag>
              ) : null}
            </span>
          </div>
        ))}
        {listeners.length === 0 ? (
          <div className="px-2 py-3 text-[12px] text-faint">
            {listenerError || t("up.noListeners")}
          </div>
        ) : null}
      </div>
    </div>
  );
}
