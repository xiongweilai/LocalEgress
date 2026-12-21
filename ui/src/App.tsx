import { useCallback, useEffect, useState } from "react";
import { ConfirmDialog } from "./components/Confirm";
import type { ConfirmRequest } from "./components/Confirm";
import { Sidebar } from "./components/Sidebar";
import type { ViewId } from "./components/Sidebar";
import { TitleBar } from "./components/TitleBar";
import { formatStamp, presetLabel } from "./lib/derive";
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
import { Connections } from "./views/Connections";
import { Overview } from "./views/Overview";
import { Quality } from "./views/Quality";
import { Rules } from "./views/Rules";
import { Settings } from "./views/Settings";
import { Upstream } from "./views/Upstream";

export interface Feedback {
  tone: "ok" | "warn" | "bad";
  text: string;
  /** Full untruncated detail, shown on hover. */
  detail?: string;
}

/** How a write report is announced: the honest state decides the dot, never the mere absence of a throw. */
export function feedbackOf(report: WriteReportDto): Feedback {
  const shown = report.pending.slice(0, 3).join("、");
  const more = report.pending.length > 3 ? ` and ${report.pending.length} more` : "";
  const pending = report.pending.length > 0 ? ` · pending service apply: ${shown}${more}` : "";
  const detail = report.pending.length > 3 ? report.pending.join("、") : undefined;
  const verified = report.verified.length > 0 ? ` · verified ${report.verified.join(" ")}` : "";
  if (report.liveState === "verified") {
    return { tone: "ok", text: `${report.liveDetail}${verified}${pending}`, detail };
  }
  if (report.liveState === "pending") {
    return { tone: "warn", text: `${report.liveDetail}${pending}`, detail };
  }
  return { tone: "warn", text: `${report.liveDetail}${pending}`, detail };
}

export default function App() {
  const [view, setView] = useState<ViewId>("overview");
  const [diag, setDiag] = useState<DiagDto | null>(null);
  const [diagError, setDiagError] = useState("");
  const [exporting, setExporting] = useState(false);
  const [recoveryNote, setRecoveryNote] = useState("");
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
  ) => {
    setBusyAction(tag);
    try {
      const report = await action();
      setFeedback(feedbackOf(report));
      setEpoch((value) => value + 1);
      after?.();
    } catch (err) {
      const text = ipc.errorText(err);
      setFeedback({ tone: "bad", text });
      onError?.(text);
    } finally {
      setBusyAction("");
    }
  };

  const onSaveUpstream = (edit: UpstreamEditDto) =>
    runWrite("upstream", () => ipc.saveUpstream(edit));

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
      title: `Switch to "${presetLabel(preset)}"?`,
      detail:
        "The new preset re-renders config.generated.yaml and hot-reloads the controller (PUT /configs?force=true), then drops the old connections." +
        "Live connections drop briefly; downloads and uploads have to reconnect.",
      confirmLabel: "Switch",
      run: () => {
        setProbe(null);
        setProbeError("");
        setProbing(true);
        void runWrite(
          "preset",
          () => ipc.setPreset(preset),
          () => void refreshProbe(true),
          // The switch failed, so there is nothing to probe: say so on the cards instead of a spinner that
          // never ends.
          (text) => {
            setProbing(false);
            setProbeError(text);
          },
        );
      },
    });

  const onSaveRules = async (rules: ipc.RuleDto[]) => {
    setBusyAction("rules");
    try {
      const report = await ipc.saveRules(rules);
      setFeedback(feedbackOf(report));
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
      title: paused ? "Pause takeover?" : "Resume takeover?",
      detail: paused
        ? "TUN is turned off and the controller hot-reloaded (tun.enable=false): this machine goes direct over the physical adapter, and every proxied connection drops."
        : "TUN is turned back on and the controller hot-reloaded (tun.enable=true): traffic returns to the tunnel and existing direct connections drop.",
      confirmLabel: paused ? "Pause" : "Resume",
      run: () => void runWrite("pause", () => ipc.setPaused(paused)),
    });

  const onReload = async () => {
    setBusyAction("reload");
    try {
      const report = await ipc.reloadConfigs();
      setFeedback({
        tone: "ok",
        text: `${report.summary} · verified ${report.verified.join(" ")}`,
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

  const onRecovery = async () => {
    try {
      const request = await ipc.requestRecovery();
      setRecoveryNote(`${formatStamp(request.requestedAt)} - submitted`);
    } catch (err) {
      setRecoveryNote(ipc.errorText(err));
    }
  };

  const onOpenRoot = () => {
    void ipc.openRoot().catch(() => undefined);
  };

  const version = snapshot?.version ?? null;
  const subtitle = snapshot?.status.time
    ? formatStamp(snapshot.status.time)
    : snapshotError
      ? "IPC unavailable"
      : "";

  const actions = {
    feedback,
    busy: busyAction,
    onSetPreset,
    onTogglePause,
    onSaveUpstream,
    onSaveSettings,
    onReload,
  };

  return (
    <div className="flex h-screen w-screen select-none flex-col overflow-hidden bg-sheet text-ink">
      <TitleBar subtitle={subtitle} />
      {confirm ? <ConfirmDialog request={confirm} onCancel={() => setConfirm(null)} /> : null}
      <div className="flex min-h-0 flex-1">
        <Sidebar active={view} onSelect={setView} root={snapshot?.root ?? ""} version={version} />
        <main className="min-w-0 flex-1 overflow-y-auto">
          <div className="px-9 py-7">
            {view === "overview" ? (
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
            {view === "upstream" ? (
              <Upstream
                config={config}
                listeners={listeners ?? []}
                snapshot={snapshot}
                listenerError={listenersError}
                actions={actions}
              />
            ) : null}
            {view === "connections" ? (
              <Connections
                data={connections}
                error={connectionsError}
                onFeedback={setFeedback}
                onRefresh={() => setEpoch((value) => value + 1)}
              />
            ) : null}
            {view === "rules" ? (
              <Rules report={feedback} onSave={onSaveRules} busy={busyAction === "rules"} />
            ) : null}
            {view === "quality" ? <Quality data={quality} error={qualityError} /> : null}
            {view === "adapters" ? <Adapters data={adapters} error={adaptersError} /> : null}
            {view === "checks" ? (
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
              />
            ) : null}
            {view === "settings" ? <Settings config={config} actions={actions} /> : null}
          </div>
        </main>
      </div>
    </div>
  );
}
