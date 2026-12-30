import type {
  AdaptersDto,
  CheckDto,
  ConfigDto,
  ConnectionsDto,
  CoreInfoDto,
  DiagDto,
  ListenerDto,
  QualityDto,
  RuleDto,
  SnapshotDto,
} from "../lib/ipc";
import { useI18n } from "../lib/i18n";
import type { Feedback } from "../App";
import { SettingsZone } from "./SettingsZone";
import { Upstream } from "./Upstream";
import { Adapters } from "./Adapters";
import { CoreManagement } from "./CoreManagement";
import { Quality } from "./Quality";
import { Diagnostics } from "./Diagnostics";

type SettingsActions = Parameters<typeof SettingsZone>[0]["actions"];
type UpstreamActions = Parameters<typeof Upstream>[0]["actions"];

/**
 * v6.0 设置与系统 — 基础设置 first (the default), then the five tools that used to hide in the subpage.
 *
 * `SettingsZone` is untouched: language, theme, system-proxy policy, autostart, agent compatibility with its
 * verify button and the patch/audit policy keep their 5.x draft transaction (`shouldSeedDraft`, dirty,
 * all-or-nothing save). Putting it as segment one makes it the top of this zone without stacking a very long
 * form above five tabs.
 *
 * "全部工具" is the whole old `Diagnostics` page, kept as one entry rather than deleted: every retired view is
 * still mounted there, which is exactly what the H3 assertion checks.
 */
export type SystemTab = "basics" | "upstream" | "adapters" | "core" | "quality" | "tools";

export function SystemZone({
  config,
  settingsActions,
  systemTab,
  onSystemTab,
  listeners,
  listenersError,
  snapshot,
  reloadSignal,
  upstreamActions,
  adapters,
  adaptersError,
  coreInfo,
  onSwitchCore,
  coreBusy,
  quality,
  qualityError,
  onOpenDiagnosticsTools,
  diagnostics,
}: {
  config: ConfigDto | null;
  settingsActions: SettingsActions;
  systemTab: SystemTab;
  onSystemTab: (tab: SystemTab) => void;
  listeners: ListenerDto[];
  listenersError: string;
  snapshot: SnapshotDto | null;
  reloadSignal: number;
  upstreamActions: UpstreamActions;
  adapters: AdaptersDto | null;
  adaptersError: string;
  coreInfo: CoreInfoDto | null;
  onSwitchCore: (target: "mihomo" | "clash-rs") => void;
  coreBusy: boolean;
  quality: QualityDto | null;
  qualityError: string;
  onOpenDiagnosticsTools: () => void;
  diagnostics: {
    checks: CheckDto[];
    checksError: string;
    connections: ConnectionsDto | null;
    connectionsError: string;
    feedback: Feedback | null;
    busy: string;
    onSaveRules: (rules: RuleDto[]) => Promise<boolean>;
    onExport: () => void;
    exporting: boolean;
    diag: DiagDto | null;
    diagError: string;
    onOpenRoot: () => void;
    onRetryRecovery: () => void;
    recovering: boolean;
    recoveryNote: string;
    onFeedback: (feedback: Feedback) => void;
    onRefresh: () => void;
    onBack: () => void;
  };
}) {
  const { t } = useI18n();

  const tabs: { id: SystemTab; label: string }[] = [
    { id: "basics", label: t("zone.nav.settings") },
    { id: "upstream", label: t("zone.diag.upstream") },
    { id: "adapters", label: t("zone.diag.adapters") },
    { id: "core", label: t("zone.nav.core") },
    { id: "quality", label: t("zone.diag.quality") },
    { id: "tools", label: t("zone.diag.title") },
  ];

  return (
    <div className="mx-auto max-w-[980px]">
      <div className="mb-4 flex flex-wrap items-center gap-3">
        <div className="atlas-seg" role="tablist">
          {tabs.map((item) => (
            <button
              key={item.id}
              type="button"
              role="tab"
              aria-selected={systemTab === item.id}
              className={`atlas-seg-btn ${systemTab === item.id ? "is-on" : ""}`}
              onClick={() => onSystemTab(item.id)}
            >
              {item.label}
            </button>
          ))}
        </div>
        <span className="text-[11px] text-faint">{t("zone.checklist.projection")}</span>
      </div>

      <div key={systemTab} className="atlas-view-enter">
        {systemTab === "basics" ? <SettingsZone config={config} actions={settingsActions} /> : null}
        {systemTab === "upstream" ? (
          <Upstream
            config={config}
            listeners={listeners}
            snapshot={snapshot}
            listenerError={listenersError}
            reloadSignal={reloadSignal}
            actions={upstreamActions}
          />
        ) : null}
        {systemTab === "adapters" ? <Adapters data={adapters} error={adaptersError} /> : null}
        {systemTab === "core" ? (
          <CoreManagement
            snapshot={snapshot}
            coreInfo={coreInfo}
            onSwitchCore={onSwitchCore}
            switching={coreBusy}
            onOpenDiagnostics={onOpenDiagnosticsTools}
          />
        ) : null}
        {systemTab === "quality" ? <Quality data={quality} error={qualityError} /> : null}
        {systemTab === "tools" ? (
          <Diagnostics
            initialTab="checks"
            onBack={diagnostics.onBack}
            checks={diagnostics.checks}
            checksError={diagnostics.checksError}
            snapshot={snapshot}
            config={config}
            listeners={listeners}
            listenersError={listenersError}
            reloadSignal={reloadSignal}
            connections={diagnostics.connections}
            connectionsError={diagnostics.connectionsError}
            quality={quality}
            qualityError={qualityError}
            adapters={adapters}
            adaptersError={adaptersError}
            feedback={diagnostics.feedback}
            busy={diagnostics.busy}
            onSaveUpstream={upstreamActions.onSaveUpstream}
            onSwitchUpstream={upstreamActions.onSwitchUpstream}
            switching={upstreamActions.switching}
            onDismissFeedback={upstreamActions.onDismissFeedback}
            onSaveRules={diagnostics.onSaveRules}
            onExport={diagnostics.onExport}
            exporting={diagnostics.exporting}
            diag={diagnostics.diag}
            diagError={diagnostics.diagError}
            onOpenRoot={diagnostics.onOpenRoot}
            onOpenSettings={() => onSystemTab("upstream")}
            onRetryRecovery={diagnostics.onRetryRecovery}
            recovering={diagnostics.recovering}
            recoveryNote={diagnostics.recoveryNote}
            onFeedback={diagnostics.onFeedback}
            onRefresh={diagnostics.onRefresh}
          />
        ) : null}
      </div>
    </div>
  );
}
