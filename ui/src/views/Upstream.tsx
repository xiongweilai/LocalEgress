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

const pinLabels: Record<number, string> = {
  11808: "upstream entry",
  9090: "controller",
  8899: "hotspot proxy",
};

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
        <SectionLabel>Upstream</SectionLabel>
        <span className="text-[11px] tabular-nums text-faint">
          {status?.activeUpstream ? `active ${status.activeUpstream}` : status?.upstream ? "upstream online" : "not carrying traffic"}
        </span>
      </div>

      <div className="mt-1 grid grid-cols-[132px_1fr_96px] gap-5">
        <Field label="Protocol">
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
        <Field label="Address">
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
        <Field label="Port">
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
        <Field label="Fallback upstreams" hint={`${fallbacks.length} entries`}>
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
          <div className="mt-1 text-[10.5px] text-faint">One per line: socks5 1.2.3.4:1080 or 1.2.3.4:1080</div>
        </Field>
        <div>
          <div className="mb-1 text-[11px] tracking-[0.04em] text-faint">Automatic switch</div>
          <div className="flex h-8 items-center gap-2.5">
            <Toggle
              checked={autoDetect}
              label="Switch upstream automatically"
              onChange={(next) => {
                setAutoDetect(next);
                touch();
              }}
            />
            <span className="text-[12px] text-muted">{autoDetect ? "fail over to a fallback" : "off"}</span>
          </div>
        </div>
      </div>

      <div className="mt-5 flex flex-wrap items-center gap-1">
        <GhostButton onClick={() => void detect()} title="Scan this machine for common HTTP / SOCKS5 proxy ports">
          Detect local proxy
        </GhostButton>
        <GhostButton onClick={() => void runTest()} disabled={testing} title="Real TCP / protocol handshake latency">
          {testing ? "testing…" : "Test upstream"}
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
          title="Validate → atomic write → controller verification"
        >
          {actions.busy === "upstream" ? "saving…" : "Save and apply"}
        </PrimaryButton>
        {dirty ? <span className="ml-1 text-[11px] text-warn">unsaved</span> : null}
      </div>

      {test || testError ? (
        <div className="mt-2 pl-2 text-[11.5px] tabular-nums text-muted">
          {testError
            ? testError
            : test
              ? `${test.ok ? "answered" : "no reply"} · ${formatMillis(test.millis)} · ${test.detail}`
              : ""}
        </div>
      ) : null}

      {actions.feedback ? (
        <div className="mt-3 flex items-start gap-2">
          <span className="mt-[5px]">
            <Tag tone={actions.feedback.tone === "ok" ? "ok" : actions.feedback.tone}>
              {actions.feedback.tone === "ok" ? "written" : actions.feedback.tone === "bad" ? "failed" : "pending"}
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
            <div className="text-[11.5px] text-faint">no local-proxy-looking port in the listener table</div>
          ) : (
            <div className="flex flex-wrap items-center gap-x-1 gap-y-1">
              <span className="mr-1 text-[11px] text-faint">Local proxy</span>
              {proxies.map((item) => (
                <button
                  key={`${item.address}:${item.port}`}
                  type="button"
                  onClick={() => apply(item)}
                  title={`${item.process || "unknown process"} · pid ${item.pid} · ${item.kind === "proxy" ? "process looks like a proxy" : "port matches a common proxy port"}`}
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
        <SectionLabel>Listeners (native enumeration · 11808 / 9090 / 8899 pinned)</SectionLabel>
        <span className="text-[11px] tabular-nums text-faint">{listeners.length} entries</span>
      </div>

      <div className="mt-2">
        <div className="grid grid-cols-[64px_1fr_64px_170px_84px] gap-3 px-2 pb-1.5 text-[11px] tracking-[0.04em] text-faint">
          <span>Port</span>
          <span>Address</span>
          <span className="text-right">PID</span>
          <span>Process</span>
          <span>Tag</span>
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
                <Tag tone="bad" title="Bound to 0.0.0.0: the contract requires the hotspot proxy to bind one adapter">
                  0.0.0.0
                </Tag>
              ) : item.pinned ? (
                <Tag tone="neutral">{pinLabels[item.port]}</Tag>
              ) : null}
            </span>
          </div>
        ))}
        {listeners.length === 0 ? (
          <div className="px-2 py-3 text-[12px] text-faint">
            {listenerError || "no listeners read (native enumeration returned nothing)"}
          </div>
        ) : null}
      </div>
    </div>
  );
}
