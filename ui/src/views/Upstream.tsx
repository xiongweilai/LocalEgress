import { useEffect, useMemo, useRef, useState } from "react";
import type {
  ConfigDto,
  EndpointTestDto,
  ListenerDto,
  LocalProxyDto,
  SnapshotDto,
  UpstreamHistoryDto,
} from "../lib/ipc";
import {
  detectLocalProxies,
  errorText,
  readUpstreamHistory,
  removeUpstreamHistory,
  testUpstream,
} from "../lib/ipc";
import { followSentence, formatMillis, formatStamp, shouldSeedDraft, saveClearsDirty } from "../lib/derive";
import { useI18n } from "../lib/i18n";
import {
  Dot,
  Field,
  GhostButton,
  PrimaryButton,
  SectionLabel,
  Segmented,
  Tag,
  Toggle,
  monoInputClass,
} from "../components/Primitives";
import { FeedbackBar } from "../components/FeedbackBar";
import { Spinner } from "../components/Confirm";
import type { Feedback } from "../App";

export interface SwitchTarget {
  kind: string;
  host: string;
  port: number;
  label: string;
}

interface Actions {
  feedback: Feedback | null;
  busy: string;
  /** First snapshot + config have landed; commit actions may be enabled. */
  ready: boolean;
  onSaveUpstream: (edit: {
    kind: string;
    host: string;
    port: number;
    fallbacks: string[];
    autoDetect: boolean;
    autoFollow: boolean;
  }) => Promise<boolean>;
  /** Opens the confirm card for one endpoint; the switch itself is the App's command. */
  onSwitchUpstream: (target: SwitchTarget) => void;
  /** True while `switch_upstream` is pending. */
  switching: boolean;
  onDismissFeedback: () => void;
}

/** `socks5 127.0.0.1:11808` — the exact target a confirm card names. */
export function endpointLabel(kind: string, host: string, port: number): string {
  return `${kind || "socks5"} ${host.trim().length > 0 ? host.trim() : "127.0.0.1"}:${port}`;
}

export function Upstream({
  config,
  listeners,
  snapshot,
  listenerError,
  reloadSignal,
  actions,
}: {
  config: ConfigDto | null;
  listeners: ListenerDto[];
  snapshot: SnapshotDto | null;
  listenerError: string;
  /** Bumped after a write, so the history is re-read instead of waiting for the next poll. */
  reloadSignal: number;
  actions: Actions;
}) {
  const { t } = useI18n();
  const status = snapshot?.status;
  const [kind, setKind] = useState("socks5");
  const [host, setHost] = useState("127.0.0.1");
  const [port, setPort] = useState("11808");
  const [fallbackText, setFallbackText] = useState("");
  const [autoDetect, setAutoDetect] = useState(true);
  const [autoFollow, setAutoFollow] = useState(true);
  const [dirty, setDirty] = useState(false);
  const [proxies, setProxies] = useState<LocalProxyDto[] | null>(null);
  const [detecting, setDetecting] = useState(false);
  const [proxyError, setProxyError] = useState("");
  const [test, setTest] = useState<EndpointTestDto | null>(null);
  const [testError, setTestError] = useState("");
  const [testing, setTesting] = useState(false);
  const [history, setHistory] = useState<UpstreamHistoryDto | null>(null);
  const [historyError, setHistoryError] = useState("");
  const [listenersOpen, setListenersOpen] = useState(false);

  // The form follows the file until the user types; after that it is theirs until a save re-seeds it.
  useEffect(() => {
    if (!shouldSeedDraft(config, dirty)) return;
    if (!config) return;
    setKind(config.upstreamKind || "socks5");
    setHost(config.upstreamHost || "127.0.0.1");
    setPort(String(config.upstreamPort || 11808));
    setFallbackText(config.fallbacks.join("\n"));
    setAutoDetect(config.autoDetect);
    setAutoFollow(config.autoFollow);
  }, [config, dirty]);

  useEffect(() => {
    let alive = true;
    void readUpstreamHistory()
      .then((dto) => {
        if (!alive) return;
        setHistory(dto);
        setHistoryError(dto.error);
      })
      .catch((err) => {
        if (alive) setHistoryError(errorText(err));
      });
    return () => {
      alive = false;
    };
  }, [reloadSignal, actions.busy]);

  const fallbacks = useMemo(
    () =>
      fallbackText
        .split("\n")
        .map((line) => line.trim())
        .filter((line) => line.length > 0),
    [fallbackText],
  );

  const draftGeneration = useRef(0);
  const touch = () => {
    draftGeneration.current += 1;
    setDirty(true);
  };

  const onSave = async () => {
    const submittedGeneration = draftGeneration.current;
    const ok = await actions.onSaveUpstream({
      kind,
      host: host.trim(),
      port: Number(port),
      fallbacks,
      autoDetect,
      autoFollow,
    });
    if (ok && saveClearsDirty(submittedGeneration, draftGeneration.current)) setDirty(false);
  };

  // The ports this product pins are configuration, not constants: the upstream row follows
  // `upstream.port` so a moved endpoint is still labelled "upstream" instead of an unlabelled port.
  const upstreamPort = config?.upstreamPort ?? 0;
  const controllerPort = config?.controllerPort ?? 9090;
  const hotspotPort = config?.hotspotProxyPort ?? 8899;
  const pinnedList = [upstreamPort, controllerPort, hotspotPort]
    .filter((value) => value > 0)
    .join(" / ");

  const pinLabel = (value: number): string => {
    if (value > 0 && value === upstreamPort) return t("up.pinUpstream");
    if (value === controllerPort) return t("up.pinController");
    if (value === hotspotPort) return t("up.pinHotspot");
    return "";
  };

  const activeEndpoint = status?.activeUpstream ?? "";

  const detect = async () => {
    setDetecting(true);
    try {
      setProxies(await detectLocalProxies());
      setProxyError("");
    } catch (err) {
      setProxyError(errorText(err));
    } finally {
      setDetecting(false);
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

  /** Fill the form from a detected row — no switch happens until the user says so. */
  const apply = (item: LocalProxyDto) => {
    setHost(item.loopback || item.address === "0.0.0.0" || item.address === "::" ? "127.0.0.1" : item.address);
    setPort(String(item.port));
    if (item.proto === "http") setKind("http");
    touch();
  };

  const forget = async (kindValue: string, hostValue: string, portValue: number) => {
    try {
      setHistory(await removeUpstreamHistory(kindValue, hostValue, portValue));
      setHistoryError("");
    } catch (err) {
      setHistoryError(errorText(err));
    }
  };

  const entries = history?.entries ?? [];
  const follow = status ? followSentence(status, t) : null;

  return (
    <div className="mx-auto max-w-[920px]">
      <div className="top-row">
        <SectionLabel>{t("up.section")}</SectionLabel>
        <span className="ml-auto text-[11px] tabular-nums text-faint">
          {status?.activeUpstream
            ? t("up.active", { name: status.activeUpstream })
            : status?.upstream
              ? t("up.online")
              : t("up.notCarrying")}
        </span>
      </div>

      <div className="two-col">
        {/* Configured endpoint */}
        <section className="card">
          <div className="field-label">{t("up.protocol")}</div>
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

          <div className="form-grid mt-4">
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

          <div className="mt-4">
            <Field label={t("up.fallbacks")} hint={t("common.entries", { n: fallbacks.length })}>
              <textarea
                value={fallbackText}
                onChange={(event) => {
                  setFallbackText(event.target.value);
                  touch();
                }}
                rows={2}
                spellCheck={false}
                placeholder={"socks5 1.2.3.4:1080"}
                className={`${monoInputClass} w-full resize-none leading-5`}
              />
            </Field>
            <div className="mt-1 text-[10.5px] text-faint">{t("up.fallbackHint")}</div>
          </div>

          <div className="mt-4 flex flex-wrap items-center gap-2.5">
            <GhostButton onClick={() => void detect()} disabled={detecting || !actions.ready} title={t("up.detectTitle")}>
              {detecting ? <Spinner /> : null}
              {t("up.detect")}
            </GhostButton>
            <GhostButton onClick={() => void runTest()} disabled={testing || !actions.ready} title={t("up.testTitle")}>
              {testing ? <Spinner /> : null}
              {t("up.test")}
            </GhostButton>
            <span style={{ flex: 1 }} />
            <PrimaryButton
              onClick={() => void onSave()}
              disabled={actions.busy !== "" || actions.switching || !actions.ready}
              title={t("up.saveTitle")}
            >
              {actions.busy === "upstream" ? t("common.saving") : t("common.save")}
            </PrimaryButton>
            {dirty ? <span className="draft">{t("common.unsaved")}</span> : null}
          </div>

          {test || testError ? (
            <div className="mt-3 pl-1 text-[11.5px] tabular-nums text-muted">
              {testError
                ? testError
                : test
                  ? `${test.ok ? t("up.answered") : t("up.noReply")} · ${formatMillis(test.millis)} · ${test.detail}`
                  : ""}
            </div>
          ) : null}
        </section>

        {/* Automatic strategy */}
        <section className="card">
          <div className="section-title">{t("up.autoSwitch")}</div>
          <div className="kv-row">
            <div className="min-w-0">
              <div className="text-[12.5px] text-ink">{t("up.autoSwitchLabel")}</div>
              <div className="text-[11px] text-faint">{autoDetect ? t("up.failover") : t("up.off")}</div>
            </div>
            <Toggle
              checked={autoDetect}
              label={t("up.autoSwitchLabel")}
              onChange={(next) => {
                setAutoDetect(next);
                touch();
              }}
            />
          </div>
          <div className="kv-row">
            <div className="min-w-0">
              <div className="text-[12.5px] text-ink">{t("up.follow")}</div>
              <div className="text-[10.5px] leading-4 text-faint">{t("up.followLabel")}</div>
            </div>
            <Toggle
              checked={autoFollow}
              label={t("up.followLabel")}
              onChange={(next) => {
                setAutoFollow(next);
                touch();
              }}
            />
          </div>
          {follow ? (
            <div className="mt-3 flex items-center gap-2 text-[11.5px] text-muted" title={follow.detail || undefined}>
              <Dot tone={follow.tone} size={6} />
              <span>{follow.text}</span>
            </div>
          ) : null}
        </section>
      </div>

      <FeedbackBar feedback={actions.feedback} onDismiss={actions.onDismissFeedback} />

      {/* Detected local proxies: only shown once a probe has run; an empty first paint must not leave a blank card. */}
      {(proxies !== null || proxyError) ? (
      <section className="card mt-5">
        <div className="section-title">{t("up.localProxy")}</div>
        {proxyError ? (
          <div className="text-[11.5px] text-bad">{proxyError}</div>
        ) : proxies ? (
          proxies.length === 0 ? (
            <div className="py-1 text-[12px] text-faint">{t("up.noLocalProxy")}</div>
          ) : (
            <div className="flex flex-col gap-0.5">
              {proxies.map((item) => (
                <div
                  key={`${item.address}:${item.port}`}
                  className="group flex h-8 items-center gap-2 rounded pl-1 pr-1 transition-colors duration-150 ease-out hover:bg-hover"
                >
                  <button
                    type="button"
                    onClick={() => apply(item)}
                    title={`${item.process || t("up.unknownProcess")} · pid ${item.pid} · ${
                      item.ok
                        ? t("up.handshake", { proto: item.proto, ms: Math.round(item.latencyMs) })
                        : t("up.noHandshake")
                    }`}
                    className="flex min-w-0 flex-1 items-center gap-2 text-left text-[11.5px] tabular-nums text-muted hover:text-ink"
                  >
                    <span className="w-[52px] shrink-0">{item.port}</span>
                    <span className="w-[70px] shrink-0 text-[10.5px] text-faint">
                      {item.process || "—"}
                    </span>
                    {item.ok ? (
                      <>
                        <span className="text-[10.5px] text-ok">{item.proto}</span>
                        <span className="text-[10.5px] tabular-nums text-faint">
                          {formatMillis(item.latencyMs)}
                        </span>
                      </>
                    ) : (
                      <span className="text-[10.5px] text-faint">{t("hist.unanswered")}</span>
                    )}
                  </button>
                  {item.ok ? (
                    <button
                      type="button"
                      onClick={() =>
                        actions.onSwitchUpstream({
                          kind: item.proto || "socks5",
                          host: "127.0.0.1",
                          port: item.port,
                          label: item.process,
                        })
                      }
                      disabled={actions.switching}
                      title={t("up.clickToSwitch")}
                      className="reveal shrink-0 rounded px-2 py-1 text-[10.5px] text-faint transition-colors duration-150 ease-out hover:bg-hover hover:text-ink disabled:opacity-40"
                    >
                      {t("hist.confirm")}
                    </button>
                  ) : null}
                </div>
              ))}
            </div>
          )
        ) : null}
      </section>
      ) : null}

      {/* History */}
      <section className="card mt-5">
        <div className="flex items-baseline justify-between">
          <SectionLabel>{t("hist.title")}</SectionLabel>
          <span className="text-[11px] text-faint">{t("hist.hint")}</span>
        </div>
        <div className="mt-2">
          {historyError ? (
            <div className="px-2 py-2 text-[11.5px] text-warn">
              {t("hist.error", { error: historyError })}
            </div>
          ) : entries.length === 0 ? (
            <div className="px-2 py-2 text-[11.5px] text-faint">{t("hist.empty")}</div>
          ) : (
            entries.map((entry) => {
              const name = endpointLabel(entry.kind, entry.host, entry.port);
              const active = activeEndpoint.length > 0 && name === activeEndpoint;
              return (
                <div
                  key={`${entry.kind}:${entry.host}:${entry.port}`}
                  className="group flex h-9 items-center gap-2 rounded px-2 transition-colors duration-150 ease-out hover:bg-hover"
                >
                  <button
                    type="button"
                    onClick={() =>
                      actions.onSwitchUpstream({
                        kind: entry.kind,
                        host: entry.host,
                        port: entry.port,
                        label: entry.label,
                      })
                    }
                    disabled={actions.switching || active}
                    title={active ? t("hist.current") : t("hist.switch")}
                    className="flex min-w-0 flex-1 items-center gap-2 text-left text-[12px] tabular-nums text-muted hover:text-ink disabled:cursor-default disabled:hover:text-muted"
                  >
                    {active ? (
                      <span className="inline-block h-[6px] w-[6px] shrink-0 rounded-full bg-ok" />
                    ) : (
                      <span className="inline-block h-[6px] w-[6px] shrink-0 rounded-full bg-[var(--stroke)]" />
                    )}
                    <span className="truncate font-mono text-[11.5px] text-ink">{name}</span>
                    {entry.label ? (
                      <span className="truncate text-[10.5px] text-faint">{entry.label}</span>
                    ) : null}
                    {active ? <Tag tone="ok">{t("hist.current")}</Tag> : null}
                    <span className="ml-auto shrink-0 text-[10.5px] tabular-nums text-faint">
                      {entry.lastUsedAt ? formatStamp(entry.lastUsedAt) : ""}
                    </span>
                  </button>
                  {actions.switching && !active ? (
                    <span className="shrink-0 text-faint">
                      <Spinner />
                    </span>
                  ) : (
                    <button
                      type="button"
                      onClick={() => void forget(entry.kind, entry.host, entry.port)}
                      title={t("hist.remove")}
                      aria-label={t("hist.remove")}
                      className="reveal shrink-0 rounded px-1.5 text-[12px] leading-5 text-faint transition-colors duration-150 ease-out hover:bg-hover hover:text-ink"
                    >
                      ×
                    </button>
                  )}
                </div>
              );
            })
          )}
        </div>
      </section>

      {/* Listeners */}
      <section className="card mt-5">
        <button
          type="button"
          onClick={() => setListenersOpen((value) => !value)}
          aria-expanded={listenersOpen}
          className="flex w-full items-baseline justify-between"
        >
          <SectionLabel>{t("up.listeners", { list: pinnedList || "—" })}</SectionLabel>
          <span className="text-[11px] tabular-nums text-faint">
            {listenersOpen ? "▾" : "▸"} {t("common.entries", { n: listeners.length })}
          </span>
        </button>
        {listenersOpen ? (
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
                  <Tag tone="neutral">{pinLabel(item.port)}</Tag>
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
        ) : null}
      </section>
    </div>
  );
}
