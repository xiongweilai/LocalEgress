import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import type { MouseEvent as ReactMouseEvent } from "react";
import type { ConnectionsDto, ProcessRuleAction, SnapshotDto, WriteReportDto } from "../lib/ipc";
import * as ipc from "../lib/ipc";
import { formatBytes, formatStamp, tunnelNotServing } from "../lib/derive";
import { useI18n } from "../lib/i18n";
import type { MessageKey } from "../lib/i18n";
import { GhostButton, SearchBox, Segmented, Tag } from "../components/Primitives";
import type { Feedback } from "../App";

/**
 * The images that carry the tunnel. A rule that proxies or rejects them is a loop, so the menu offers
 * nothing for them — the backend refuses the write as well, and both gates exist on purpose: the view
 * cannot be trusted to be the only entry point, and a user cannot be trusted to know why a click did nothing.
 */
const LOOPBACK_PROTECTED = ["xray.exe", "mihomo.exe", "speedlink.exe"];

const isProtected = (process: string) => LOOPBACK_PROTECTED.includes(basename(process).toLowerCase());

/** The image name, never the path: mihomo reports `C:\…\chrome.exe`, a rule carries the name only. */
function basename(process: string): string {
  const trimmed = process.trim();
  const cut = Math.max(trimmed.lastIndexOf("\\"), trimmed.lastIndexOf("/"));
  return cut >= 0 ? trimmed.slice(cut + 1) : trimmed;
}

const MENU_WIDTH = 184;
const MENU_HEIGHT = 212;
const TOAST_MS = 4000;

const ACTIONS: { action: ProcessRuleAction; key: MessageKey }[] = [
  { action: "PROXY", key: "conn.forceProxy" },
  { action: "DIRECT", key: "conn.forceDirect" },
  { action: "REJECT", key: "conn.reject" },
];

interface Menu {
  x: number;
  y: number;
  process: string;
}

interface Toast {
  tone: "ok" | "warn" | "bad";
  text: string;
}

export function Connections({
  data,
  error,
  snapshot,
  onFeedback,
  onRefresh,
  onOpenChecks,
}: {
  data: ConnectionsDto | null;
  error: string;
  /** The service's own state word; a failed TUN start means zero rows has a reason worth naming. */
  snapshot: SnapshotDto | null;
  /** The one place a write result is announced, so Connections speaks with the same voice as the rest. */
  onFeedback: (feedback: Feedback) => void;
  /** Bumped after a write: the list re-reads now instead of up to two seconds later. */
  onRefresh: () => void;
  onOpenChecks: () => void;
}) {
  const { t } = useI18n();
  const [query, setQuery] = useState("");
  const [menu, setMenu] = useState<Menu | null>(null);
  const [pending, setPending] = useState("");
  const [custom, setCustom] = useState<string[]>([]);
  const [toast, setToast] = useState<Toast | null>(null);
  const [tab, setTab] = useState<"process" | "detail">("process");
  const toastTimer = useRef<number | null>(null);

  const showToast = useCallback((next: Toast) => {
    setToast(next);
    if (toastTimer.current !== null) window.clearTimeout(toastTimer.current);
    toastTimer.current = window.setTimeout(() => setToast(null), TOAST_MS);
  }, []);

  useEffect(
    () => () => {
      if (toastTimer.current !== null) window.clearTimeout(toastTimer.current);
    },
    [],
  );

  // Which processes carry a custom rule. Read once and after every write; a hand-edited config shows up on
  // the next write or on the next visit, and the pill is decoration, never the source of truth for a click.
  const loadCustom = useCallback(async () => {
    try {
      const report = await ipc.readRules();
      setCustom(
        report.rules
          .filter((rule) => rule.kind.toLowerCase() === "process")
          .map((rule) => basename(rule.value).toLowerCase()),
      );
    } catch {
      setCustom([]);
    }
  }, []);

  useEffect(() => {
    void loadCustom();
  }, [loadCustom]);

  // A menu that survives a scroll or an Esc is a menu that outlives its row.
  useEffect(() => {
    if (!menu) return;
    const close = () => setMenu(null);
    const onKey = (event: KeyboardEvent) => {
      if (event.key === "Escape") close();
    };
    window.addEventListener("keydown", onKey);
    window.addEventListener("scroll", close, true);
    window.addEventListener("resize", close);
    return () => {
      window.removeEventListener("keydown", onKey);
      window.removeEventListener("scroll", close, true);
      window.removeEventListener("resize", close);
    };
  }, [menu]);

  const processes = useMemo(() => {
    const list = data?.processes ?? [];
    const needle = query.trim().toLowerCase();
    if (needle.length === 0) return list;
    return list.filter((item) => item.process.toLowerCase().includes(needle));
  }, [data, query]);

  // The snapshot can say, provably, that no traffic *can* arrive: the supervisor recorded a failed TUN
  // start, or the adapter is down while the service claims to run. Zero rows then has a cause worth naming.
  const tunnelBroken = snapshot ? tunnelNotServing(snapshot.status) : false;

  const rows = useMemo(() => {
    const list = data?.rows ?? [];
    const needle = query.trim().toLowerCase();
    if (needle.length === 0) return list;
    return list.filter(
      (item) =>
        item.process.toLowerCase().includes(needle) ||
        item.destination.toLowerCase().includes(needle) ||
        item.rule.toLowerCase().includes(needle) ||
        item.outbound.toLowerCase().includes(needle),
    );
  }, [data, query]);

  const openMenu = (process: string) => (event: ReactMouseEvent) => {
    event.preventDefault();
    event.stopPropagation();
    if (pending !== "") return;
    setMenu({ x: event.clientX, y: event.clientY, process: basename(process) });
  };

  const hasCustom = (process: string) => custom.includes(basename(process).toLowerCase());

  const apply = async (process: string, action: ProcessRuleAction) => {
    setMenu(null);
    setPending(process);
    try {
      const report: WriteReportDto = await ipc.setProcessRule(process, action);
      onFeedback({
        tone: report.liveState === "verified" ? "ok" : "warn",
        text: report.liveDetail,
      });
      const chosen = ACTIONS.find((item) => item.action === action);
      showToast({
        tone: report.liveState === "verified" ? "ok" : "warn",
        text:
          action === "RESET"
            ? t("conn.toastReset", { process })
            : t("conn.toastApplied", {
                process,
                action: chosen ? t(chosen.key) : action,
              }),
      });
      await loadCustom();
      onRefresh();
    } catch (err) {
      const text = ipc.errorText(err);
      onFeedback({ tone: "bad", text });
      showToast({ tone: "bad", text });
    } finally {
      setPending("");
    }
  };

  const copyName = async (process: string) => {
    setMenu(null);
    try {
      await ipc.copyText(process);
      showToast({ tone: "ok", text: t("conn.toastCopied", { process }) });
    } catch (err) {
      showToast({ tone: "bad", text: ipc.errorText(err) });
    }
  };

  const menuGuarded = menu ? isProtected(menu.process) : false;

  return (
    <div className="w-full">
      <section className="atlas-glass mb-4 p-5">
        <div className="flex flex-wrap items-center gap-6">
          <div className="flex items-baseline gap-2">
            <span className="metric-big">{data?.active ?? 0}</span>
            <span className="text-[11.5px] text-faint">{t("conn.active")}</span>
          </div>
          <div className="flex items-baseline gap-3 text-[11.5px] tabular-nums text-faint">
            <span>↓ {formatBytes(data?.downloadTotal ?? 0)}</span>
            <span>↑ {formatBytes(data?.uploadTotal ?? 0)}</span>
            <span>{data ? formatStamp(data.checkedAt) : ""}</span>
          </div>
          <div className="ml-auto w-[220px]">
            <SearchBox value={query} onChange={setQuery} placeholder={t("conn.search")} />
          </div>
        </div>
      </section>

      {error ? (
        <div className="mb-4 text-[11.5px] text-faint">{error}</div>
      ) : null}

      <section className="atlas-glass mb-4 p-5">
        <div className="flex flex-wrap items-center justify-between gap-2">
          <Segmented
            value={tab}
            options={[
              { id: "process", label: `${t("conn.byProcess")} · ${processes.length}` },
              { id: "detail", label: `${t("conn.detail")} · ${rows.length}` },
            ]}
            onChange={setTab}
          />
          <span className="text-[11px] text-faint">{t("conn.rightClickHint")}</span>
        </div>

        {tab === "process" ? (
          <>
            <div className="mt-2 grid grid-cols-[1fr_88px_88px_64px_76px] gap-3 border-b border-line px-3 pb-2.5 text-[11px] font-semibold text-muted">
              <span>{t("conn.colProcess")}</span>
              <span className="text-right">↓</span>
              <span className="text-right">↑</span>
              <span className="text-right">{t("conn.colConnections")}</span>
              <span className="text-right">{t("conn.colProxied")}</span>
            </div>
            {processes.map((item) => (
              <div
                key={item.process}
                onContextMenu={openMenu(item.process)}
                className={[
                  "reveal grid grid-cols-[1fr_88px_88px_64px_76px] items-center gap-3 border-b border-line px-3 py-[11px] text-[12.5px] last:border-b-0",
                  pending === basename(item.process) ? "opacity-60" : "",
                ].join(" ")}
              >
                <span className="flex min-w-0 items-center gap-1.5">
                  <span className="truncate text-ink" title={item.process}>
                    {item.process}
                  </span>
                  {hasCustom(item.process) ? (
                    <Tag title={t("conn.pillTitle")}>{t("conn.pill")}</Tag>
                  ) : null}
                </span>
                <span className="text-right tabular-nums text-muted">{formatBytes(item.download)}</span>
                <span className="text-right tabular-nums text-muted">{formatBytes(item.upload)}</span>
                <span className="text-right tabular-nums text-faint">{item.count}</span>
                <span className="flex items-center justify-end gap-1.5">
                  {item.proxiedPct >= 100 ? (
                    <Tag tone="info">100%</Tag>
                  ) : item.proxiedPct <= 0 ? (
                    <span className="text-[11.5px] text-faint">{t("conn.direct")}</span>
                  ) : (
                    <span className="text-[11.5px] tabular-nums text-body">{item.proxiedPct}%</span>
                  )}
                </span>
              </div>
            ))}
            {processes.length === 0 ? (
              <div className="px-2 py-3 text-[12px]">
                {error ? (
                  <span className="text-faint">{t("conn.controllerUnavailable")}</span>
                ) : query ? (
                  <span className="text-faint">{t("conn.noMatchingProcess")}</span>
                ) : tunnelBroken ? (
                  <span className="flex flex-wrap items-center gap-2">
                    <span className="text-warn">{t("conn.tunNotServing")}</span>
                    <GhostButton onClick={onOpenChecks} className="whitespace-nowrap">
                      {t("conn.tunNotServingAction")}
                    </GhostButton>
                  </span>
                ) : (
                  <span className="text-faint">{t("conn.noActive")}</span>
                )}
              </div>
            ) : null}
          </>
        ) : (
          <>
            <div className="mt-2 grid grid-cols-[128px_1fr_104px_92px_80px_72px] gap-3 border-b border-line px-3 pb-2.5 text-[11px] font-semibold text-muted">
              <span>{t("conn.colProcess")}</span>
              <span>{t("conn.colTarget")}</span>
              <span>{t("conn.colRule")}</span>
              <span>{t("conn.colOutbound")}</span>
              <span className="text-right">↓</span>
              <span className="text-right">↑</span>
            </div>
            <div className="max-h-[46vh] overflow-y-auto">
              {rows.map((item, index) => (
                <div
                  key={`${item.process}:${item.destination}:${index}`}
                  onContextMenu={openMenu(item.process)}
                  className="reveal grid grid-cols-[128px_1fr_104px_92px_80px_72px] items-center gap-3 border-b border-line px-3 py-[11px] text-[12.5px] last:border-b-0"
                  title={`${item.destination} · ${item.outbound}`}
                >
                  <span className="flex min-w-0 items-center gap-1">
                    <span className="truncate text-muted">{item.process}</span>
                    {hasCustom(item.process) ? (
                      <Tag title={t("conn.pillTitle")}>{t("conn.pill")}</Tag>
                    ) : null}
                  </span>
                  <span className="truncate tabular-nums text-ink">{item.destination}</span>
                  <span className="truncate text-[11.5px] text-faint">{item.rule || "—"}</span>
                  <span className="truncate text-[11.5px]">
                    {item.outbound === "DIRECT" ? (
                      <span className="text-faint">{t("conn.direct")}</span>
                    ) : item.outbound === "REJECT" ? (
                      <span className="text-bad">REJECT</span>
                    ) : (
                      <Tag tone="info" title={t("conn.proxiedTitle", { outbound: item.outbound })}>
                        {item.outbound}
                      </Tag>
                    )}
                  </span>
                  <span className="text-right tabular-nums text-muted">{formatBytes(item.download)}</span>
                  <span className="text-right tabular-nums text-faint">{formatBytes(item.upload)}</span>
                </div>
              ))}
              {rows.length === 0 ? (
                <div className="px-2 py-3 text-[12px] text-faint">
                  {query ? t("conn.noMatchingConnection") : t("conn.noDetail")}
                </div>
              ) : null}
            </div>
          </>
        )}
      </section>

      {menu ? (
        <>
          {/* One transparent catcher over the whole window: outside click, or a right-click elsewhere. */}
          <div
            className="fixed inset-0 z-40"
            onMouseDown={() => setMenu(null)}
            onContextMenu={(event) => {
              event.preventDefault();
              setMenu(null);
            }}
          />
          <div
            role="menu"
            className="fixed z-50 w-[184px] rounded-lg py-1 shadow-[0_8px_28px_rgba(17,24,39,0.14)]"
            style={{
              background: "var(--card)",
              backdropFilter: "blur(16px)",
              left: Math.max(8, Math.min(menu.x, window.innerWidth - MENU_WIDTH - 8)),
              top: Math.max(8, Math.min(menu.y, window.innerHeight - MENU_HEIGHT - 8)),
            }}
          >
            <div className="truncate px-3 pb-1 pt-0.5 text-[11px] text-faint" title={menu.process}>
              {menu.process}
            </div>
            {ACTIONS.map((item) => (
              <MenuItem
                key={item.action}
                label={t(item.key)}
                disabled={menuGuarded}
                onSelect={() => void apply(menu.process, item.action)}
              />
            ))}
            {menuGuarded ? (
              <div className="px-3 pb-1 pt-0.5 text-[10.5px] text-faint">{t("conn.loopback")}</div>
            ) : null}
            <div className="my-1 h-px bg-line" />
            <MenuItem
              label={t("conn.reset")}
              disabled={menuGuarded || !hasCustom(menu.process)}
              onSelect={() => void apply(menu.process, "RESET")}
            />
            <MenuItem label={t("conn.copyName")} onSelect={() => void copyName(menu.process)} />
          </div>
        </>
      ) : null}

      {toast ? (
        <div className="pointer-events-none fixed inset-x-0 bottom-8 z-50 flex justify-center">
          <div
            className={[
              "max-w-[560px] truncate rounded-lg px-3 py-1.5 text-[12px] shadow-[0_8px_28px_rgba(17,24,39,0.14)]",
              toast.tone === "ok" ? "text-ink" : toast.tone === "warn" ? "text-warn" : "text-bad",
            ].join(" ")}
            style={{ background: "var(--card)", backdropFilter: "blur(16px)" }}
          >
            {toast.text}
          </div>
        </div>
      ) : null}
    </div>
  );
}

/** One row of the context menu: flat, borderless, and only tinted while the pointer is on it. */
function MenuItem({
  label,
  disabled,
  onSelect,
}: {
  label: string;
  disabled?: boolean;
  onSelect: () => void;
}) {
  return (
    <button
      type="button"
      role="menuitem"
      disabled={disabled}
      onMouseDown={(event) => event.stopPropagation()}
      onClick={onSelect}
      className={[
        "block w-full px-3 py-[5px] text-left text-[12.5px] transition-colors duration-100 ease-out",
        disabled
          ? "cursor-default text-faint"
          : "text-ink hover:bg-hover",
      ].join(" ")}
    >
      {label}
    </button>
  );
}
