import { useCallback, useEffect, useRef, useState } from "react";
import { listen, type UnlistenFn } from "@tauri-apps/api/event";
import { ConfirmDialog } from "./components/Confirm";
import type { ConfirmRequest } from "./components/Confirm";
import { ZoneNav } from "./components/ZoneNav";
import type { ZoneId } from "./components/ZoneNav";
import { TitleBar } from "./components/TitleBar";
import { AmbientCanvas } from "./components/AmbientCanvas";
import { FeedbackBar } from "./components/FeedbackBar";
import { ProgressStage } from "./components/ProgressStage";
import type { BarTone } from "./components/IndeterminateBar";
import { TakeoverConfirmBar } from "./components/TakeoverConfirmBar";
import {
  beginConfirm,
  confirmVerdict,
  formatStamp,
  presetLabel,
  recoveryOutcome,
  snapshotClock,
  snapshotDriveSignature,
  TAKEOVER_DRIVE_MAX_MS,
  TAKEOVER_DRIVE_UNCHANGED_MS,
  takeoverDriveExit,
  takeoverJustLanded,
  takeoverServiceGate,
  takeoverStageKey,
  titleOrbTone,
  type TakeoverConfirm,
} from "./lib/derive";
import { useI18n } from "./lib/i18n";
import type { Translate } from "./lib/i18n";
import { usePolled } from "./lib/usePolled";
import { openAdapterSettings } from "./lib/win";
import * as ipc from "./lib/ipc";
import type {
  DiagDto,
  SettingsEditDto,
  SnapshotDto,
  UpstreamEditDto,
  WriteReportDto,
} from "./lib/ipc";
import { StatusOverview } from "./views/StatusOverview";
import { LinkZone } from "./views/LinkZone";
import type { LinkTab } from "./views/LinkZone";
import { RepairZone } from "./views/RepairZone";
import type { RepairTab } from "./views/RepairZone";
import { SystemZone } from "./views/SystemZone";
import type { SystemTab } from "./views/SystemZone";
import type { RepairAction } from "./lib/repair";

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

/** v6.1.3: one snapshot read with a deadline, so a hung IPC call cannot defeat the 30 s ceiling. */
function readSnapshotBounded(ms: number): Promise<SnapshotDto> {
  return new Promise((resolve, reject) => {
    let settled = false;
    const timer = window.setTimeout(() => {
      if (settled) return;
      settled = true;
      reject(new Error(`snapshot read timed out after ${ms} ms`));
    }, ms);
    ipc.readSnapshot().then(
      (value) => {
        if (settled) return;
        settled = true;
        window.clearTimeout(timer);
        resolve(value);
      },
      (error) => {
        if (settled) return;
        settled = true;
        window.clearTimeout(timer);
        reject(error);
      },
    );
  });
}

/**
 * What a submitted recovery actually produced, read back from the snapshot instead of assumed; the pure
 * function lives in `derive.ts` so the three answers stay testable.
 */
export default function App() {
  const { t } = useI18n();
  /**
   * v6.0: four destinations instead of five corridors. `Diagnostics` still exists, as the last tab of
   * 设置与系统, so the H3 "every retired view is still reachable" contract is unchanged.
   */
  const [zone, setZone] = useState<ZoneId>("overview");
  const [linkTab, setLinkTab] = useState<LinkTab>("connections");
  const [repairTab, setRepairTab] = useState<RepairTab>("checklist");
  const [systemTab, setSystemTab] = useState<SystemTab>("basics");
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
  // Bumped after every successful write so the pollers re-read immediately instead of up to 30 s later.
  const [epoch, setEpoch] = useState(0);
  // The one modal: an action that interrupts traffic is announced before it runs, never after.
  const [confirm, setConfirm] = useState<ConfirmRequest | null>(null);
  /** True while `switch_upstream` is pending: the card shows a spinner and refuses a second click. */
  const [switchBusy, setSwitchBusy] = useState(false);
  const [takeoverBusyState, setTakeoverBusyState] = useState(false);
  // v6.0.3 — the takeover / release stage band under the zone nav. The window remembers only *that* the
  // operator asked and *when*; every word it shows is a projection of the service's own steps.
  const [stageIntent, setStageIntent] = useState<"takeover" | "release" | "">("");
  /** True while a strong-kill consent is open in the main flow, so nobody has to hunt for it in Relay Center. */
  const [killConsent, setKillConsent] = useState(false);
  const [killConsentBusy, setKillConsentBusy] = useState(false);
  /** True while tray Quit is running its 3-second proxy-restore exit animation. */
  const [exiting, setExiting] = useState(false);
  const [exitSeconds, setExitSeconds] = useState(3);
  const [exitRestored, setExitRestored] = useState<string | null | undefined>(undefined);
  /**
   * v5.1: quitting also hands the tunnel back, so the overlay has more to say than "restoring a proxy":
   * `releasing` → `released` → `done`, or `release-timeout` when the service never reported standby.
   */
  const [exitStage, setExitStage] = useState<"checking" | "releasing" | "released" | "release-timeout" | "done">(
    "checking",
  );
  /**
   * v5.1: the 30-second confirmation window that starts the moment a takeover first reads `taken-over`.
   * `null` means no window is open; `kept` is the user taking responsibility and stops the clock for good.
   */
  const [confirmWindow, setConfirmWindow] = useState<TakeoverConfirm | null>(null);
  /** The clock the banner reads. Ticked while a window is open, so the countdown is real, not cosmetic. */
  const [confirmNow, setConfirmNow] = useState(() => Date.now());
  /** The phase seen on the previous poll: only a *transition into* `taken-over` may arm a countdown. */
  const phaseSeen = useRef<string>("");

  const snapshotReader = useCallback(() => ipc.readSnapshot(), [epoch]);
  const { value: snapshot, error: snapshotError } = usePolled(snapshotReader, 1500);
  const liveServiceRunning = snapshot?.serviceRunning === true;

  // A modal opened over a live service must not stay up after the service stops or its snapshot goes stale.
  useEffect(() => {
    if (!liveServiceRunning) setKillConsent(false);
  }, [liveServiceRunning]);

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

  // The watchdog closes a leftover loopback system proxy only when TUN is active, and restores it when
  // takeover stops or is cancelled; announce both on the shared feedback bar.
  useEffect(() => {
    const unlisteners: UnlistenFn[] = [];
    let countdown: number | undefined;
    void listen<{ endpoint: string }>("residual-proxy-cleared", (event) => {
      setFeedback({ tone: "ok", text: t("proxy.cleared", { endpoint: event.payload.endpoint }) });
    }).then((fn) => unlisteners.push(fn));
    void listen<{ endpoint: string }>("system-proxy-restored", (event) => {
      setFeedback({ tone: "ok", text: t("proxy.restored", { endpoint: event.payload.endpoint }) });
    }).then((fn) => unlisteners.push(fn));
    void listen<{ delayMs: number }>("app-exiting", (event) => {
      // The quit path raises the window and paints this overlay *before* it hands the tunnel back; this line
      // goes to `data/logs/gui-exit.log` so the overlay's presence is provable afterwards instead of assumed.
      void ipc.noteExitVisible().catch(() => {});
      // A quit releases the tunnel on its own: the confirmation window must not fire a second release.
      setConfirmWindow(null);
      const secs = Math.max(1, Math.ceil((event.payload?.delayMs ?? 3000) / 1000));
      setExitSeconds(secs);
      setExitRestored(undefined);
      setExitStage("checking");
      setExiting(true);
      if (countdown !== undefined) window.clearInterval(countdown);
      countdown = window.setInterval(() => {
        setExitSeconds((prev) => (prev > 1 ? prev - 1 : 0));
      }, 1000);
    })
      .then((fn) => unlisteners.push(fn))
      .catch((error: unknown) => {
        // `listen` is a `plugin:event|listen` call: a missing `core:event:default` makes it reject and the
        // handler above never runs. That silent rejection is what once hid the whole exit overlay, so it gets
        // said out loud rather than swallowed.
        console.error("listen(app-exiting) failed:", ipc.errorText(error));
      });
    void listen<{ stage?: string; restoredEndpoint: string | null }>("app-exiting-status", (event) => {
      const stage = event.payload?.stage;
      if (stage) setExitStage(stage as typeof exitStage);
      if (stage === "done" || !stage) setExitRestored(event.payload?.restoredEndpoint ?? null);
    }).then((fn) => unlisteners.push(fn));
    return () => {
      if (countdown !== undefined) window.clearInterval(countdown);
      for (const fn of unlisteners) fn();
    };
  }, [t]);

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

  /**
   * v6.0.3 — one place that drops a takeover/release request *and* raises the stage band.
   *
   * The band is not decoration: it is opened the moment the intent leaves the window and stays until the
   * service's own phase says the run is over. `stageSawEntering` is what tells a real failure apart from the
   * stale `verify` an earlier run left on a standby machine.
   */
  const stageSawEntering = useRef(false);
  const requestStageTakeover = useCallback(async (intent: "takeover" | "release") => {
    setStageIntent(intent);
    stageSawEntering.current = false;
    setTakeoverBusyState(true);
    try {
      await ipc.requestTakeover(intent);
      setEpoch((value) => value + 1);
      window.setTimeout(() => setEpoch((value) => value + 1), 3000);
    } catch (err) {
      setFeedback({ tone: "bad", text: ipc.errorText(err) });
      setStageIntent("");
    } finally {
      setTakeoverBusyState(false);
    }
  }, []);

  /**
   * K1/K2: one deliberate takeover or release intent; the service owns the whole state machine.
   *
   * 6.0.3: a takeover on a machine where another TUN holds the route cannot verify until that TUN is gone, so
   * the consent for removing it is asked here — in the flow the operator is already in — instead of pointing
   * at the bottom of another page.
   */
  const onTakeover = useCallback(
    (intent: "takeover" | "release") => {
      const blocked = takeoverServiceGate(snapshot, t);
      if (blocked) {
        setKillConsent(false);
        setFeedback({ tone: "bad", text: blocked });
        return;
      }
      const kill = snapshot?.status.audit?.kill;
      if (intent === "takeover" && kill?.state === "offered" && kill.device) {
        setKillConsent(true);
        return;
      }
      void requestStageTakeover(intent);
    },
    [requestStageTakeover, snapshot, t],
  );

  /**
   * v6.1.2 — after an approval the service consumes it on its next heartbeat, and that heartbeat can land
   * before or after any fixed timer. One 3.2 s timer used to land early now and then: the takeover request
   * met the still-open gate, the service stayed in 待机, and the operator had to click 接管流量 a second
   * time. So watch the snapshot instead: refresh it every second, and the moment the gate has cleared and
   * the service is still 待机, send the takeover once; stop as soon as the phase says entering / taken-over.
   *
   * v6.1.3 — the driver must never hammer the IPC surface or swallow failures. It bumps the shared epoch
   * only when the snapshot signature really changed, counts consecutive read failures, and exits with a
   * visible error when the service is stopped, reads keep failing, the snapshot stays frozen for 7 s while
   * a request is pending, or the 30 s hard ceiling is reached.
   */
  const killDriveToken = useRef(0);
  const driveTakeoverAfterKill = useCallback(async (initialSignature: string) => {
    const token = ++killDriveToken.current;
    const startedAt = Date.now();
    let lastSig = initialSignature;
    let lastChangeAt = startedAt;
    let lastSentAt = 0;
    let failures = 0;
    let lastFailure = "";
    const say = (exit: string, detail = "") => {
      if (exit === "service-stopped") {
        setFeedback({ tone: "bad", text: t("drive.serviceStopped") });
      } else if (exit === "snapshot-failed") {
        setFeedback({
          tone: "bad",
          text: t("drive.snapshotFailed", { n: failures, detail: detail || "—" }),
        });
      } else if (exit === "unchanged") {
        setFeedback({
          tone: "bad",
          text: t("drive.snapshotUnchanged", { n: Math.round(TAKEOVER_DRIVE_UNCHANGED_MS / 1000) }),
        });
      } else if (exit === "timeout") {
        setFeedback({ tone: "bad", text: t("drive.timeout") });
      }
    };

    while (killDriveToken.current === token) {
      const beforeWait = Date.now();
      const remaining = TAKEOVER_DRIVE_MAX_MS - (beforeWait - startedAt);
      if (remaining <= 0) {
        say("timeout");
        return;
      }
      await new Promise((resolve) => window.setTimeout(resolve, Math.min(1000, remaining)));
      if (killDriveToken.current !== token) return;

      let snap: SnapshotDto;
      try {
        snap = await readSnapshotBounded(2000);
        failures = 0;
      } catch (err) {
        failures += 1;
        lastFailure = ipc.errorText(err);
        const exit = takeoverDriveExit({
          serviceRunning: true,
          failures,
          elapsedMs: Date.now() - startedAt,
          unchangedMs: 0,
          requestPending: false,
        });
        if (exit === "snapshot-failed" || exit === "timeout") {
          say(exit, lastFailure);
          return;
        }
        continue;
      }

      if (!snap.serviceRunning) {
        say("service-stopped");
        return;
      }

      const now = Date.now();
      const sig = snapshotDriveSignature(snap);
      if (sig !== lastSig) {
        lastSig = sig;
        lastChangeAt = now;
        setEpoch((value) => value + 1);
      }
      const phase = snap.status.takeover?.phase ?? "";
      if (phase === "entering" || phase === "taken-over") return;
      const gate = snap.status.audit?.kill?.state ?? "";
      const gateClear = gate !== "offered" && gate !== "executing";
      if (phase === "standby" && gateClear && now - lastSentAt > 6000) {
        lastSentAt = now;
        void requestStageTakeover("takeover");
      }
      const requestPending =
        gate === "offered" || gate === "executing" || (lastSentAt > 0 && phase === "standby");
      const exit = takeoverDriveExit({
        serviceRunning: true,
        failures,
        elapsedMs: now - startedAt,
        unchangedMs: now - lastChangeAt,
        requestPending,
      });
      if (exit) {
        say(exit, lastFailure);
        return;
      }
    }
  }, [requestStageTakeover, t]);

  /** The consent the band asks for: remove the offered device, then start the takeover this click wanted. */
  const approveKillAndTakeOver = useCallback(async () => {
    const kill = snapshot?.status.audit?.kill;
    if (!kill?.device) return;
    const signatureAtClick = snapshotDriveSignature(snapshot);
    setKillConsentBusy(true);
    try {
      await ipc.requestKill("approved", kill.device, kill.deviceName);
      setKillConsent(false);
      setEpoch((value) => value + 1);
      void driveTakeoverAfterKill(signatureAtClick);
    } catch (err) {
      setFeedback({ tone: "bad", text: ipc.errorText(err) });
    } finally {
      setKillConsentBusy(false);
    }
  }, [driveTakeoverAfterKill, snapshot]);

  /**
   * v5.1 — the release the 30 s window fires when nobody confirmed.
   *
   * Deliberately the same request the 释放接管 button sends: the service owns terminate + adapter removal +
   * DNS flush + proxy restore, so an automatic release is not a second, thinner path.
   */
  const onConfirmTimeout = useCallback(async () => {
    setTakeoverBusyState(true);
    try {
      await ipc.requestTakeover("release");
      setFeedback({ tone: "warn", text: t("confirm.expired") });
      setEpoch((value) => value + 1);
      window.setTimeout(() => setEpoch((value) => value + 1), 3000);
    } catch (err) {
      setFeedback({ tone: "bad", text: ipc.errorText(err) });
    } finally {
      setTakeoverBusyState(false);
    }
  }, [t]);

  const onKeepTakeover = useCallback(() => {
    setConfirmWindow(null);
    setFeedback({ tone: "ok", text: t("confirm.kept") });
  }, [t]);

  const onReleaseTakeover = useCallback(() => {
    // Clearing first is the symmetry rule: the timer must not fire on top of a release the user just asked for.
    setConfirmWindow(null);
    void onTakeover("release");
  }, [onTakeover]);

  // Arm on the transition only. A window that opens on an already-taken-over machine must never start a
  // countdown nobody asked for, and leaving `taken-over` (hand release, tray Quit) cancels whatever is open.
  const phaseNow = snapshot?.status.takeover?.phase ?? "";
  // 6.0.3: `entering`/`releasing` observed at least once is what makes a fall back to standby a real failure
  // rather than the stale verify an earlier run left behind on an idle machine.
  useEffect(() => {
    if (phaseNow === "entering" || phaseNow === "releasing") stageSawEntering.current = true;
  }, [phaseNow]);
  useEffect(() => {
    if (takeoverJustLanded(phaseSeen.current, phaseNow)) {
      const at = Date.now();
      setConfirmNow(at);
      setConfirmWindow(beginConfirm(at));
    } else if (phaseNow !== "taken-over") {
      setConfirmWindow(null);
    }
    phaseSeen.current = phaseNow;
  }, [phaseNow]);

  useEffect(() => {
    if (!confirmWindow || confirmWindow.kept) return;
    const timer = window.setInterval(() => setConfirmNow(Date.now()), 500);
    return () => window.clearInterval(timer);
  }, [confirmWindow]);

  const confirmState = confirmWindow ? confirmVerdict(confirmWindow, phaseNow, confirmNow) : null;

  // Fire exactly once: the window is cleared before the request goes out, so the next render cannot re-fire.
  useEffect(() => {
    if (confirmState !== "expired") return;
    setConfirmWindow(null);
    void onConfirmTimeout();
  }, [confirmState, onConfirmTimeout]);

  /** L: one repair card, one action, one re-check — never a "fix everything" switch (L5). */
  const onRepairAction = useCallback(async (action: RepairAction) => {
    if (action === "open-relay") {
      setZone("repair");
      setRepairTab("relay");
      return;
    }
    // 6.0.3: a v6 leak on a v4-only tunnel has no in-app fix, so the card opens Windows' adapter list — the
    // one place where TCP/IPv6 is actually switched off. No request is sent, nothing on the machine changes.
    if (action === "ipv6-guide") {
      try {
        await openAdapterSettings();
      } catch (err) {
        setFeedback({ tone: "bad", text: ipc.errorText(err) });
      }
      return;
    }
    try {
      if (action === "takeover") {
        onTakeover("takeover");
      } else if (action === "patch:j4.1" || action === "patch:j4.3") {
        await ipc.requestPatch(action.slice("patch:".length));
        setFeedback({ tone: "ok", text: `${action.slice("patch:".length)} · ${t("zone.relay.after")}` });
      } else if (action === "compat") {
        if (!config) return;
        await ipc.saveSettings({
          preset: config.rulesPreset,
          proxyMode: config.proxyMode,
          ipv6: config.ipv6,
          disableIpv6OnTun: config.disableIpv6OnTun,
          hotspotCompat: config.hotspotCompat,
          hotspotProxyPort: config.hotspotProxyPort,
          autoClearResidualProxy: config.autoClearResidualProxy,
          logRotateMb: config.logRotateMb,
          logKeep: config.logKeep,
          agentCompat: true,
          agentCompatDomains: config.agentCompatDomains,
          autoPatch: config.autoPatch,
          auditEnabled: config.auditEnabled,
          auditMaxAgeS: config.auditMaxAgeS,
          auditDebounceS: config.auditDebounceS,
        });
        await ipc.flushDnsCache();
        await ipc.requestAudit();
        setFeedback({ tone: "ok", text: t("zone.settings.recheckNotice") });
      } else if (action === "audit") {
        await ipc.requestAudit();
      }
      setEpoch((value) => value + 1);
      window.setTimeout(() => setEpoch((value) => value + 1), 6000);
    } catch (err) {
      setFeedback({ tone: "bad", text: ipc.errorText(err) });
    }
  }, [config, onTakeover, t]);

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
  const onSetPreset = (preset: string) =>
    setConfirm({
      title: t("app.switchTitle", { preset: presetLabel(preset, t) }),
      detail: t("app.switchDetail"),
      confirmLabel: t("app.switch"),
      run: () => void runWrite("preset", () => ipc.setPreset(preset)),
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
      if (answer === "running") {
        // The SCM has just flipped to Running; give the supervisor a beat to publish the fresh status.json.
        window.setTimeout(() => setEpoch((value) => value + 1), 1200);
      }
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
  // v6.0 B3: the title-bar orb reports the machine, not the page: mint = carried, rose = conflict/leak,
  // grey = standby. v6.1.3: a stopped service is always grey, regardless of what the old snapshot claims.
  const orbTone = titleOrbTone(snapshot);
  const orbBusy =
    takeoverBusyState || switchBusy || checkBusy || busyAction !== "" || exitStage === "releasing";

  const subtitle =
    snapshot && !snapshot.serviceRunning
      ? t("titlebar.serviceStopped", { time: snapshotClock(snapshot) })
      : snapshot?.status.time
        ? formatStamp(snapshot.status.time)
        : snapshotError
          ? t("app.ipcUnavailable")
          : "";

  /**
   * The one full-width stage band under the zone nav. Only long, user-initiated jobs raise it, and each job
   * says where it is working ("DoH · 竞争 TUN · SMHNR") instead of leaving a bare spinner on screen.
   *
   * 6.0.3: a takeover has its own band and it outranks the others — it is the one job that changes who owns
   * the network, and it used to be a single grey line of text waiting on `verify`.
   */
  const stagePhaseNow = snapshot?.status.takeover?.phase ?? "";
  const stageFailed = stageIntent === "takeover" && stageSawEntering.current && stagePhaseNow === "standby";
  const stageLanded =
    (stageIntent === "takeover" && stagePhaseNow === "taken-over") ||
    (stageIntent === "release" && stagePhaseNow === "standby");

  // A landed run says "完成" for a moment, a failed one keeps its reason on screen long enough to read.
  useEffect(() => {
    if (!stageLanded && !stageFailed) return;
    const timer = window.setTimeout(() => setStageIntent(""), stageFailed ? 12000 : 2600);
    return () => window.clearTimeout(timer);
  }, [stageLanded, stageFailed]);

  // A request the service never answers must not leave a moving bar on screen for ever: the band gives up
  // after 45 s and the reason, if there is one, is in the snapshot line next to the control.
  useEffect(() => {
    if (!stageIntent) return;
    const timer = window.setTimeout(() => setStageIntent(""), 45000);
    return () => window.clearTimeout(timer);
  }, [stageIntent]);

  const takeoverStageLine: { title: string; detail: string; tone: BarTone } | null = (() => {
    if (!stageIntent) return null;
    const key = stageFailed ? "failed" : takeoverStageKey(snapshot?.status ?? null, stageIntent);
    if (key === "done")
      return {
        title: stageIntent === "release" ? t("stage.takeoverStep.released") : t("stage.takeoverStep.done"),
        detail: "",
        tone: "mint",
      };
    if (key === "failed") {
      const reason = snapshot?.status.takeover?.reason || snapshot?.status.takeover?.verify || "—";
      return { title: t("stage.takeoverStep.failed", { reason }), detail: "", tone: "rose" };
    }
    if (key === "kill") return { title: t("stage.takeoverStep.kill"), detail: t("stage.takeoverDetail"), tone: "clay" };
    if (key === "verify") return { title: t("stage.takeoverStep.verify"), detail: t("stage.takeoverDetail"), tone: "mint" };
    return {
      title: stageIntent === "release" ? t("stage.takeoverStep.release") : t("stage.takeoverStep.start"),
      detail: t(stageIntent === "release" ? "stage.releaseDetail" : "stage.takeoverDetail"),
      tone: "default",
    };
  })();

  const stageLine: { title: string; detail: string; tone: BarTone } | null =
    takeoverStageLine ??
    (checkBusy
      ? { title: t("stage.check"), detail: t("stage.checkDetail"), tone: "mint" }
      : busyAction === "reload" || busyAction === "rules" || busyAction === "preset"
        ? { title: t("stage.rules"), detail: t("stage.rulesDetail"), tone: "default" }
        : busyAction === "compat"
          ? { title: t("stage.compat"), detail: t("stage.compatDetail"), tone: "default" }
          : null);

  const killOffer = snapshot?.status.audit?.kill ?? null;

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
      <div className="relative z-[1] shrink-0">
        <TitleBar subtitle={subtitle} version={version} orbTone={orbTone} orbBusy={orbBusy} />
      </div>
      <ZoneNav active={zone} onSelect={setZone} />
      {stageLine ? (
        <div className="mx-auto w-full max-w-[1120px] shrink-0 px-4 pb-3">
          <ProgressStage title={stageLine.title} detail={stageLine.detail} tone={stageLine.tone} />
        </div>
      ) : null}
      {confirm ? (
        <ConfirmDialog request={confirm} busy={switchBusy} onCancel={() => setConfirm(null)} />
      ) : null}
      {/* 6.0.3: the strong-kill consent the takeover needs, asked where the operator already is. */}
      {killConsent && killOffer && liveServiceRunning ? (
        <ConfirmDialog
          busy={killConsentBusy}
          onCancel={() => setKillConsent(false)}
          request={{
            title: t("kill.confirmTitle", { name: killOffer.deviceName }),
            detail: t("kill.confirmDetail"),
            confirmLabel: t("kill.confirmRun"),
            busyLabel: t("ck.killRunning"),
            holdOpen: true,
            run: () => void approveKillAndTakeOver(),
          }}
        />
      ) : null}
      {confirmWindow && confirmState === "running" ? (
        <TakeoverConfirmBar
          window={confirmWindow}
          now={confirmNow}
          busy={takeoverBusyState}
          onKeep={onKeepTakeover}
          onRelease={onReleaseTakeover}
        />
      ) : null}
      <main className="relative z-[1] min-h-0 flex-1 overflow-y-auto">
        <div className="mx-auto w-full max-w-[1120px] px-4 pb-11 pt-[18px]">
          <div key={zone} className="atlas-view-enter">
            {zone === "overview" ? (
              <>
                {/* 统一动作反馈：总览顶部一条，任何写操作的结论都落在同一处。 */}
                <div className="mb-3">
                  <FeedbackBar feedback={feedback} onDismiss={() => setFeedback(null)} />
                </div>
                <StatusOverview
                  snapshot={snapshot}
                  adapters={adapters}
                  config={config}
                  connections={connections}
                  onCheckNow={() => void onCheckNow()}
                  checking={checkBusy}
                  onOpenChecklist={() => {
                    setZone("repair");
                    setRepairTab("checklist");
                  }}
                  checks={checks ?? []}
                  onOpenLink={() => setZone("link")}
                  onRepairAction={(action) => void onRepairAction(action)}
                  onTakeover={(intent) => void onTakeover(intent)}
                  onStartService={() => void onStartService()}
                  serviceStarting={busyAction === "service"}
                  takeoverBusy={takeoverBusyState}
                />
              </>
            ) : null}

            {zone === "link" ? (
              <LinkZone
                connections={connections}
                connectionsError={connectionsError}
                snapshot={snapshot}
                onFeedback={setFeedback}
                onRefresh={() => setEpoch((value) => value + 1)}
                onOpenChecks={() => {
                  setZone("repair");
                  setRepairTab("checks");
                }}
                rulesReport={feedback}
                onSaveRules={onSaveRules}
                rulesBusy={busyAction === "rules"}
                tab={linkTab}
                onTab={setLinkTab}
              />
            ) : null}

            {zone === "repair" ? (
              <>
                {/* v6.1.3: blocked takeover / repair refusals must be visible in Relay center too. */}
                <div className="mb-3">
                  <FeedbackBar feedback={feedback} onDismiss={() => setFeedback(null)} />
                </div>
                <RepairZone
                  tab={repairTab}
                  onTab={setRepairTab}
                  snapshot={snapshot}
                  config={config}
                  checks={checks ?? []}
                  checksError={checksError}
                  onRepairAction={(action) => void onRepairAction(action)}
                  onRecheck={() => void onCheckNow()}
                  onRetry={() => setEpoch((value) => value + 1)}
                  busy={takeoverBusyState || checkBusy}
                  onFeedback={setFeedback}
                  onTakeover={(intent) => void onTakeover(intent)}
                  takeoverBusy={takeoverBusyState}
                  onOpenSettings={() => {
                    setZone("system");
                    setSystemTab("basics");
                  }}
                  onRetryRecovery={() => void onRecovery()}
                  recovering={recovering}
                  recoveryNote={recoveryNote}
                />
              </>
            ) : null}

            {zone === "system" ? (
              <SystemZone
                config={config}
                settingsActions={actions}
                systemTab={systemTab}
                onSystemTab={setSystemTab}
                listeners={listeners ?? []}
                listenersError={listenersError}
                snapshot={snapshot}
                reloadSignal={epoch}
                upstreamActions={{
                  feedback,
                  busy: busyAction,
                  ready,
                  onSaveUpstream,
                  onSwitchUpstream,
                  switching: switchBusy,
                  onDismissFeedback: () => setFeedback(null),
                }}
                adapters={adapters}
                adaptersError={adaptersError}
                coreInfo={coreInfo}
                onSwitchCore={(target) => void onSwitchCore(target)}
                coreBusy={coreBusy}
                quality={quality}
                qualityError={qualityError}
                onExport={() => void onExport()}
                exporting={exporting}
                diag={diag}
                diagError={diagError}
                onOpenRoot={onOpenRoot}
              />
            ) : null}
          </div>
        </div>
      </main>
      {exiting ? (
        <div
          // `bg-sheet/90` compiled to nothing — `sheet` is a bare `var(--bg)`, so Tailwind cannot apply an
          // opacity to it and silently drops the utility. A quit needs a backdrop that cannot disappear, so
          // the dark wash is an explicit colour and the card sits on top of it.
          className="fixed inset-0 z-[999] flex items-center justify-center"
          style={{ backgroundColor: "rgba(12, 12, 14, 0.62)" }}
          role="status"
          aria-live="polite"
        >
          <ProgressStage
            boxed
            title={t("exit.title")}
            detail={
              exitStage === "releasing"
                ? t("exit.releasing")
                : exitStage === "released"
                  ? t("exit.released")
                  : exitStage === "release-timeout"
                    ? t("exit.releaseTimeout")
                    : exitStage === "done"
                      ? exitRestored
                        ? t("exit.doneRestored", { endpoint: exitRestored })
                        : t("exit.done")
                      : t("exit.checking")
            }
            note={t("exit.countdown", { s: exitSeconds })}
            tone={exitStage === "release-timeout" ? "rose" : "mint"}
          />
        </div>
      ) : null}
    </div>
  );
}
