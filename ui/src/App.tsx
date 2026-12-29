import { useCallback, useEffect, useState } from "react";
import { listen, type UnlistenFn } from "@tauri-apps/api/event";
import { ConfirmDialog } from "./components/Confirm";
import type { ConfirmRequest } from "./components/Confirm";
import { TopNav, NAV_ITEMS } from "./components/TopNav";
import { ZoneNav } from "./components/ZoneNav";
import type { ZoneId } from "./components/ZoneNav";
import type { ViewId } from "./components/TopNav";
import { TitleBar } from "./components/TitleBar";
import { AmbientCanvas } from "./components/AmbientCanvas";
import { formatStamp, presetLabel, recoveryOutcome } from "./lib/derive";
import { useI18n } from "./lib/i18n";
import type { Translate } from "./lib/i18n";
import { usePolled } from "./lib/usePolled";
import * as ipc from "./lib/ipc";
import type {
  DiagDto,
  ProbeDto,
  SettingsEditDto,
  UpstreamEditDto,
  WriteReportDto,
} from "./lib/ipc";
import { Adapters } from "./views/Adapters";
import { Checks } from "./views/Checks";
import { Checklist } from "./views/Checklist";
import { StatusOverview } from "./views/StatusOverview";
import { RelayCenter } from "./views/RelayCenter";
import { CoreManagement } from "./views/CoreManagement";
import { SettingsZone } from "./views/SettingsZone";
import { Diagnostics } from "./views/Diagnostics";
import type { DiagnosticsTab } from "./views/Diagnostics";
import { Connections } from "./views/Connections";
import { Overview } from "./views/Overview";
import { Quality } from "./views/Quality";
import { Rules } from "./views/Rules";
import { Settings } from "./views/Settings";
import { Upstream } from "./views/Upstream";

export interface Feedback {
  tone: "ok" | "warn" | "bad" | "idle";
  text: string;
  /** Full untruncated detail, shown on hover. */
  detail?: string;
}

/**
 * How a write report is announced: the honest state decides the dot, never the mere absence of a throw.
 *
 * The visible sentence is localized (`fb.verified` / `fb.pending` / `fb.unchanged`) plus the fields the
 * controller echoed back; the English technical sentence from Rust rides along as the tooltip instead of
 * being the only thing a Chinese user can read.
 */
export function feedbackOf(report: WriteReportDto, t: Translate): Feedback {
  const shown = report.pending.slice(0, 3).join("、");
  const more = report.pending.length > 3 ? t("common.andMore", { n: report.pending.length }) : "";
  const pending = report.pending.length > 0 ? t("common.pendingApply", { list: `${shown}${more}` }) : "";
  const verified =
    report.verified.length > 0 ? t("common.verified", { list: report.verified.join(" ") }) : "";
  const summary =
    report.liveState === "verified"
      ? t("fb.verified")
      : report.liveState === "unchanged"
        ? t("fb.unchanged")
        : t("fb.pending");
  const tone: Feedback["tone"] =
    report.liveState === "verified" ? "ok" : report.liveState === "pending" ? "warn" : "warn";
  return {
    tone,
    text: `${summary}${verified}${pending}`,
    detail: report.liveDetail || undefined,
  };
}

/**
 * What a submitted recovery actually produced, read back from the snapshot instead of assumed; the pure
 * function lives in `derive.ts` so the three answers stay testable.
 */
export default function App() {
  const { t } = useI18n();
  const [view, setView] = useState<ViewId>("overview");
  // G5 step one: five-zone layout with a one-step rollback to the previous (legacy) layout.
  const [layout, setLayout] = useState<"zones" | "legacy">("zones");
  const [zone, setZone] = useState<ZoneId>("status");
  /** The old check area, now a diagnostics subpage of the zone layout. */
  const [diagnosticsOpen, setDiagnosticsOpen] = useState(false);
  const [diagnosticsTab, setDiagnosticsTab] = useState<DiagnosticsTab>("checks");
  const [checkBusy, setCheckBusy] = useState(false);
  const [coreBusy, setCoreBusy] = useState(false);
  const [diag, setDiag] = useState<DiagDto | null>(null);
  const [diagError, setDiagError] = useState("");
  const [exporting, setExporting] = useState(false);
  const [recoveryNote, setRecoveryNote] = useState("");
  /** True while a recovery request is being submitted and its outcome read back; blocks a second click. */
  const [recovering, setRecovering] = useState(false);
  const [feedback, setFeedback] = useState<Feedback | null>(null);
  const [busyAction, setBusyAction] = useState("");
  const [probe, setProbe] = useState<ProbeDto | null>(null);
  const [probing, setProbing] = useState(false);
  /** Why the probe itself could not run (the command threw); a per-side reason lives on the probe payload. */
  const [probeError, setProbeError] = useState("");
  // Bumped after every successful write so the pollers re-read immediately instead of up to 30 s later.
  const [epoch, setEpoch] = useState(0);
  // The one modal: an action that interrupts traffic is announced before it runs, never after.
  const [confirm, setConfirm] = useState<ConfirmRequest | null>(null);
  /** True while `switch_upstream` is pending: the card shows a spinner and refuses a second click. */
  const [switchBusy, setSwitchBusy] = useState(false);

  const snapshotReader = useCallback(() => ipc.readSnapshot(), [epoch]);
  const { value: snapshot, error: snapshotError } = usePolled(snapshotReader, 1500);

  const adaptersReader = useCallback(() => ipc.listAdapters(), [epoch]);
  const { value: adapters, error: adaptersError } = usePolled(adaptersReader, 5000);

  const listenersReader = useCallback(() => ipc.listListeners(), [epoch]);
  const { value: listeners, error: listenersError } = usePolled(listenersReader, 5000);

  const checksReader = useCallback(() => ipc.readChecks(), [epoch]);
  const { value: checks, error: checksError } = usePolled(checksReader, 5000);

  const configReader = useCallback(() => ipc.readConfig(), [epoch]);
  const { value: config } = usePolled(configReader, 30000);

  const coreInfoReader = useCallback(() => ipc.readCoreInfo(), [epoch]);
  const { value: coreInfo } = usePolled(coreInfoReader, 5000);

  // Boot gate: the first snapshot and config are the two facts every view depends on. Until they land,
  // primary actions are disabled so the user cannot click into an empty/half-loaded state. A 5 s stall is
  // surfaced as an honest message with retry / start-service instead of an endless spinner.
  const [bootStuck, setBootStuck] = useState(false);
  const ready = snapshot !== null && config !== null;

  useEffect(() => {
    if (ready) {
      setBootStuck(false);
      return;
    }
    const timer = window.setTimeout(() => setBootStuck(true), 5000);
    return () => window.clearTimeout(timer);
  }, [ready]);

  const onRetryBoot = useCallback(() => {
    setBootStuck(false);
    setEpoch((value) => value + 1);
  }, []);

  // The live lane: one controller round trip every two seconds, as the contract asks.
  const connectionsReader = useCallback(() => ipc.readConnections(), [epoch]);
  const { value: connections, error: connectionsError } = usePolled(connectionsReader, 2000);

  // The quality window samples every 15 s inside the process; polling faster would only re-read the
  // same ring buffer, so this matches the cadence rather than fighting it.
  const qualityReader = useCallback(() => ipc.readQuality(), [epoch]);
  const { value: quality, error: qualityError } = usePolled(qualityReader, 15000);

  useEffect(() => {
    let alive = true;
    void ipc
      .cachedExitIps()
      .then((cached) => {
        if (alive && cached) setProbe(cached);
      })
      .catch(() => undefined);
    return () => {
      alive = false;
    };
  }, []);

  // The watchdog closes a leftover loopback system proxy on the GUI side; announce it on the shared bar.
  useEffect(() => {
    let unlisten: UnlistenFn | undefined;
    void listen<{ endpoint: string }>("residual-proxy-cleared", (event) => {
      setFeedback({ tone: "ok", text: t("proxy.cleared", { endpoint: event.payload.endpoint }) });
    }).then((fn) => {
      unlisten = fn;
    });
    return () => {
      unlisten?.();
    };
  }, [t]);

  const refreshProbe = useCallback(async (force: boolean) => {
    setProbing(true);
    try {
      setProbe(await ipc.probeExitIps(force));
      setProbeError("");
    } catch (err) {
      // The call itself failed: there is no partial answer to show, so both cards say unreachable with this reason.
      setProbe(null);
      setProbeError(ipc.errorText(err));
      setFeedback({ tone: "bad", text: ipc.errorText(err) });
    } finally {
      setProbing(false);
    }
  }, []);

  /** H2 核心管理: drop a core-switch request; the service owns heal/spawn/verify and automatic rollback. */
  const onSwitchCore = useCallback(async (target: "mihomo" | "clash-rs") => {
    setCoreBusy(true);
    try {
      await ipc.requestCoreSwitch(target);
      setEpoch((value) => value + 1);
      await new Promise((resolve) => window.setTimeout(resolve, 6000));
      const after = await ipc.readSnapshot();
      setEpoch((value) => value + 1);
      const notice = after.status.lastError;
      setFeedback(
        notice
          ? { tone: "warn", text: notice }
          : { tone: "ok", text: `${t("zone.core.switch")}: ${target}` },
      );
    } catch (err) {
      setFeedback({ tone: "bad", text: ipc.errorText(err) });
    } finally {
      setCoreBusy(false);
    }
  }, [t]);

  /** G5 "立即检查": ask the service for a fresh report; the audit block in status.json stays the truth. */
  const onCheckNow = useCallback(async () => {
    setCheckBusy(true);
    try {
      await ipc.requestAudit();
      setEpoch((value) => value + 1);
    } catch (err) {
      setFeedback({ tone: "bad", text: ipc.errorText(err) });
    } finally {
      setCheckBusy(false);
    }
  }, []);

  // One probe on open, without force: a cached answer is reused and failures are not retried for 30 min.
  useEffect(() => {
    const timer = window.setTimeout(() => void refreshProbe(false), 700);
    return () => window.clearTimeout(timer);
  }, [refreshProbe]);

  const runWrite = async (
    tag: string,
    action: () => Promise<WriteReportDto>,
    after?: () => void,
    onError?: (text: string) => void,
  ): Promise<boolean> => {
    setBusyAction(tag);
    try {
      const report = await action();
      setFeedback(feedbackOf(report, t));
      setEpoch((value) => value + 1);
      after?.();
      return true;
    } catch (err) {
      const text = ipc.errorText(err);
      setFeedback({ tone: "bad", text });
      onError?.(text);
      return false;
    } finally {
      setBusyAction("");
    }
  };

  const onSaveUpstream = (edit: UpstreamEditDto) =>
    runWrite("upstream", () => ipc.saveUpstream(edit));

  /**
   * One-click switch to a remembered upstream.
   *
   * The card states the exact endpoint, then the button's spinner is bound to the real command: nothing here
   * resolves a timer. On success every poller is re-read (`epoch`) and the exit IP is re-probed with `force`,
   * so the Overview and the listener table cannot be left showing the previous endpoint. On failure the
   * spinner stops at once and the exact error is shown — the card is not closed over a lie.
   */
  const onSwitchUpstream = (target: { kind: string; host: string; port: number; label: string }) => {
    const endpoint = `${target.kind} ${target.host}:${target.port}`;
    setConfirm({
      title: t("hist.confirmTitle", { endpoint }),
      detail: t("hist.confirmDetail"),
      confirmLabel: t("hist.confirm"),
      busyLabel: t("hist.switching"),
      holdOpen: true,
      run: () => {
        setSwitchBusy(true);
        void (async () => {
          try {
            const report = await ipc.switchUpstream(
              target.kind,
              target.host,
              target.port,
              target.label,
            );
            setFeedback(feedbackOf(report, t));
            setEpoch((value) => value + 1);
            await refreshProbe(true);
          } catch (err) {
            setFeedback({ tone: "bad", text: ipc.errorText(err) });
            setEpoch((value) => value + 1);
          } finally {
            setSwitchBusy(false);
            setConfirm(null);
          }
        })();
      },
    });
  };

  const onSaveSettings = (edit: SettingsEditDto) =>
    runWrite("settings", () => ipc.saveSettings(edit));

  // Switching a preset now re-renders the rules and hot-reloads the core, so it drops live connections for
  // a moment: the dialog says so before anything is written.
  //
  // Both address cards are emptied the instant the switch starts, and both are re-probed once the read-back
  // has confirmed the new rules. Leaving the previous preset's exit IP on screen next to a button that says
  // global is the "empty button" illusion the user reported: the number was real, it just belonged to the old mode.
  const onSetPreset = (preset: string) =>
    setConfirm({
      title: t("app.switchTitle", { preset: presetLabel(preset, t) }),
      detail: t("app.switchDetail"),
      confirmLabel: t("app.switch"),
      run: () => {
        setProbe(null);
        setProbeError("");
        setProbing(true);
        void runWrite(
          "preset",
          () => ipc.setPreset(preset),
          () => void refreshProbe(true),
          // The switch failed, so there is nothing to probe: stop the spinner and keep the write error on the
          // feedback bar only. Do not feed it into the IP tiles as a probe failure.
          () => {
            setProbing(false);
            setProbeError("");
          },
        );
      },
    });

  const onSaveRules = async (rules: ipc.RuleDto[]) => {
    setBusyAction("rules");
    try {
      const report = await ipc.saveRules(rules);
      setFeedback(feedbackOf(report, t));
      setEpoch((value) => value + 1);
      return true;
    } catch (err) {
      setFeedback({ tone: "bad", text: ipc.errorText(err) });
      return false;
    } finally {
      setBusyAction("");
    }
  };

  // Pausing closes the TUN, which is where every proxied connection lives: announced, then applied.
  const onTogglePause = (paused: boolean) =>
    setConfirm({
      title: paused ? t("app.pauseTitle") : t("app.resumeTitle"),
      detail: paused ? t("app.pauseDetail") : t("app.resumeDetail"),
      confirmLabel: paused ? t("app.pause") : t("app.resume"),
      run: () => void runWrite("pause", () => ipc.setPaused(paused)),
    });

  const onReload = async () => {
    setBusyAction("reload");
    try {
      const report = await ipc.reloadConfigs();
      setFeedback({
        tone: "ok",
        text: `${report.summary}${t("common.verified", { list: report.verified.join(" ") })}`,
      });
      setEpoch((value) => value + 1);
    } catch (err) {
      setFeedback({ tone: "bad", text: ipc.errorText(err) });
    } finally {
      setBusyAction("");
    }
  };

  const onExport = async () => {
    setExporting(true);
    try {
      const report = await ipc.exportDiag(null, null, false);
      setDiag(report);
      setDiagError("");
    } catch (err) {
      setDiagError(ipc.errorText(err));
    } finally {
      setExporting(false);
    }
  };

  // The service answers a request on its own tick, and a recovery that unloads a leftover device sleeps a
  // couple of seconds before the core can start. Six seconds covers one tick plus that wait; the answer is
  // then read from the snapshot, never assumed.
  const RECOVERY_SETTLE_MS = 6000;

  const onRecovery = async () => {
    if (recovering) return;
    setRecovering(true);
    setRecoveryNote(t("app.recoveryWaiting"));
    try {
      await ipc.requestRecovery();
      await new Promise((resolve) => window.setTimeout(resolve, RECOVERY_SETTLE_MS));
      setEpoch((value) => value + 1);
      try {
        const after = await ipc.readSnapshot();
        setRecoveryNote(recoveryOutcome(after.status, t));
      } catch {
        setRecoveryNote(t("app.recoveryUnread"));
      }
    } catch (err) {
      setRecoveryNote(ipc.errorText(err));
    } finally {
      setRecovering(false);
    }
  };

  // Self-help: the service is stopped or the controller did not answer, and the user should not have to open
  // an elevated shell. The command now polls the SCM itself, so the reply is the truth: `running`, or
  // `elevation-requested` while the UAC prompt waits for the user, or an error saying it never came up.
  const onStartService = async () => {
    setBusyAction("service");
    try {
      const answer = await ipc.startService();
      setEpoch((value) => value + 1);
      await refreshProbe(true);
      setFeedback(
        answer === "running"
          ? { tone: "ok", text: t("ov.serviceRunning") }
          : { tone: "idle", text: t("ov.serviceElevated") },
      );
    } catch (err) {
      setFeedback({ tone: "bad", text: t("ov.serviceTimeout", { detail: ipc.errorText(err) }) });
      setEpoch((value) => value + 1);
    } finally {
      setBusyAction("");
    }
  };

  const onOpenRoot = () => {
    void ipc.openRoot().catch(() => undefined);
  };

  // A success notice clears itself; an error or a warning waits for the `×`. A failure that disappears on its
  // own is a failure nobody can act on.
  useEffect(() => {
    if (!feedback || (feedback.tone !== "ok" && feedback.tone !== "idle")) return;
    const timer = window.setTimeout(() => setFeedback(null), 6000);
    return () => window.clearTimeout(timer);
  }, [feedback]);

  const version = snapshot?.version ?? null;
  const navLabels = Object.fromEntries(NAV_ITEMS.map((item) => [item.id, t(item.label)])) as Record<
    ViewId,
    string
  >;
  const subtitle = snapshot?.status.time
    ? formatStamp(snapshot.status.time)
    : snapshotError
      ? t("app.ipcUnavailable")
      : "";

  const actions = {
    feedback,
    busy: busyAction,
    ready,
    bootStuck,
    onRetryBoot,
    onSetPreset,
    onTogglePause,
    onSaveUpstream,
    onSaveSettings,
    onReload,
    onSwitchUpstream,
    switching: switchBusy,
    onStartService,
    recovering,
    onDismissFeedback: () => setFeedback(null),
  };

  return (
    <div className="relative flex h-screen w-screen select-none flex-col overflow-hidden bg-sheet text-ink">
      <AmbientCanvas />
      <div className="ambient-glow" aria-hidden>
        <i></i>
        <i></i>
        <i></i>
      </div>
      <div className="relative z-[1] shrink-0">
        <TitleBar subtitle={subtitle} version={version} />
        {layout === "zones" ? null : <TopNav active={view} onSelect={setView} labels={navLabels} />}
      </div>
      {layout === "zones" ? (
        <ZoneNav
          active={zone}
          onSelect={(id) => {
            setZone(id);
            setDiagnosticsOpen(false);
          }}
          onRollback={() => {
            setLayout("legacy");
            setDiagnosticsOpen(false);
          }}
        />
      ) : (
        <button
          type="button"
          onClick={() => setLayout("zones")}
          className="relative z-[1] shrink-0 self-start px-4 py-1 text-[11px] text-faint hover:text-ink"
        >
          {t("zone.forward")}
        </button>
      )}
      {confirm ? (
        <ConfirmDialog request={confirm} busy={switchBusy} onCancel={() => setConfirm(null)} />
      ) : null}
      <main className="relative z-[1] min-h-0 flex-1 overflow-y-auto">
        <div className="px-9 py-7">
            {layout === "zones" && !diagnosticsOpen && zone === "status" ? (
              <StatusOverview
                snapshot={snapshot}
                adapters={adapters}
                config={config}
                onCheckNow={() => void onCheckNow()}
                checking={checkBusy}
                onOpenChecklist={() => setZone("checklist")}
                onOpenDiagnostics={() => setDiagnosticsOpen(true)}
              />
            ) : null}
            {layout === "zones" && !diagnosticsOpen && zone === "checklist" ? (
              <Checklist snapshot={snapshot} onOpenDiagnostics={() => setDiagnosticsOpen(true)} />
            ) : null}
            {layout === "zones" && !diagnosticsOpen && zone === "relay" ? (
              <RelayCenter
                snapshot={snapshot}
                config={config}
                onRetry={() => setEpoch((value) => value + 1)}
                onFeedback={setFeedback}
              />
            ) : null}
            {layout === "zones" && !diagnosticsOpen && zone === "core" ? (
              <CoreManagement
                snapshot={snapshot}
                coreInfo={coreInfo}
                onSwitchCore={(target) => void onSwitchCore(target)}
                switching={coreBusy}
                onOpenDiagnostics={() => {
                  setDiagnosticsTab("checks");
                  setDiagnosticsOpen(true);
                }}
              />
            ) : null}
            {layout === "zones" && !diagnosticsOpen && zone === "settings" ? (
              <SettingsZone
                config={config}
                actions={{
                  ...actions,
                  onOpenDiagnostics: () => {
                    setDiagnosticsTab("upstream");
                    setDiagnosticsOpen(true);
                  },
                }}
              />
            ) : null}
            {layout === "zones" && diagnosticsOpen ? (
              <Diagnostics
                initialTab={diagnosticsTab}
                onBack={() => {
                  setDiagnosticsOpen(false);
                  setZone("status");
                }}
                checks={checks ?? []}
                checksError={checksError}
                snapshot={snapshot}
                config={config}
                listeners={listeners ?? []}
                listenersError={listenersError}
                reloadSignal={epoch}
                connections={connections}
                connectionsError={connectionsError}
                quality={quality}
                qualityError={qualityError}
                adapters={adapters}
                adaptersError={adaptersError}
                feedback={feedback}
                busy={busyAction}
                onSaveUpstream={onSaveUpstream}
                onSwitchUpstream={onSwitchUpstream}
                switching={switchBusy}
                onDismissFeedback={() => setFeedback(null)}
                onSaveRules={onSaveRules}
                onExport={() => void onExport()}
                exporting={exporting}
                diag={diag}
                diagError={diagError}
                onOpenRoot={onOpenRoot}
                onOpenSettings={() => setDiagnosticsTab("upstream")}
                onRetryRecovery={() => void onRecovery()}
                recovering={recovering}
                recoveryNote={recoveryNote}
                onFeedback={setFeedback}
                onRefresh={() => setEpoch((value) => value + 1)}
              />
            ) : null}
            {layout === "legacy" && view === "overview" ? (
              <Overview
                snapshot={snapshot}
                adapters={adapters}
                config={config}
                connections={connections}
                connectionsError={connectionsError}
                probe={probe}
                probing={probing}
                probeError={probeError}
                onRefreshProbe={() => void refreshProbe(true)}
                onRecovery={onRecovery}
                recoveryNote={recoveryNote}
                actions={actions}
              />
            ) : null}
            {layout === "legacy" && view === "upstream" ? (
              <Upstream
                config={config}
                listeners={listeners ?? []}
                snapshot={snapshot}
                listenerError={listenersError}
                reloadSignal={epoch}
                actions={actions}
              />
            ) : null}
            {layout === "legacy" && view === "connections" ? (
              <Connections
                data={connections}
                error={connectionsError}
                snapshot={snapshot}
                onFeedback={setFeedback}
                onRefresh={() => setEpoch((value) => value + 1)}
                onOpenChecks={() => setView("checks")}
              />
            ) : null}
            {layout === "legacy" && view === "rules" ? (
              <Rules report={feedback} onSave={onSaveRules} busy={busyAction === "rules"} />
            ) : null}
            {layout === "legacy" && view === "quality" ? <Quality data={quality} error={qualityError} /> : null}
            {layout === "legacy" && view === "adapters" ? <Adapters data={adapters} error={adaptersError} /> : null}
            {layout === "legacy" && view === "checks" ? (
              <Checks
                checks={checks ?? []}
                checksError={checksError}
                snapshot={snapshot}
                config={config}
                onExport={() => void onExport()}
                exporting={exporting}
                diag={diag}
                diagError={diagError}
                onOpenRoot={onOpenRoot}
                onOpenSettings={() => setView("settings")}
                onRetryRecovery={() => void onRecovery()}
                recovering={recovering}
                recoveryNote={recoveryNote}
              />
            ) : null}
            {layout === "legacy" && view === "settings" ? <Settings config={config} actions={actions} /> : null}
          </div>
        </main>
    </div>
  );
}
