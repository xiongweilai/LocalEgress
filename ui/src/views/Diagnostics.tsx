import { useState } from "react";
import type {
  AdaptersDto,
  CheckDto,
  ConfigDto,
  ConnectionsDto,
  DiagDto,
  ListenerDto,
  QualityDto,
  RuleDto,
  SnapshotDto,
} from "../lib/ipc";
import { useI18n } from "../lib/i18n";
import type { MessageKey } from "../lib/i18n";
import { GhostButton } from "../components/Primitives";
import { Adapters } from "./Adapters";
import { Checks } from "./Checks";
import { Connections } from "./Connections";
import { Quality } from "./Quality";
import { Rules } from "./Rules";
import { Upstream } from "./Upstream";
import type { Feedback } from "../App";

/**
 * H3 step one: the legacy views survive here as a diagnostics subpage, so hiding the old navigation
 * never drops a capability. Connections, rule editing, quality curve, adapter/hotspot table and the
 * upstream/ports editor all keep their exact previous implementation; only the audit table is suppressed
 * in Checks so 检查表 remains the single source of truth.
 */
export function Diagnostics({
  initialTab,
  onBack,
  checks,
  checksError,
  snapshot,
  config,
  listeners,
  listenersError,
  reloadSignal,
  connections,
  connectionsError,
  quality,
  qualityError,
  adapters,
  adaptersError,
  feedback,
  busy,
  onSaveUpstream,
  onSwitchUpstream,
  switching,
  onDismissFeedback,
  onSaveRules,
  onExport,
  exporting,
  diag,
  diagError,
  onOpenRoot,
  onOpenSettings,
  onRetryRecovery,
  recovering,
  recoveryNote,
  onFeedback,
  onRefresh,
}: {
  initialTab?: DiagnosticsTab;
  onBack: () => void;
  checks: CheckDto[];
  checksError: string;
  snapshot: SnapshotDto | null;
  config: ConfigDto | null;
  listeners: ListenerDto[];
  listenersError: string;
  reloadSignal: number;
  connections: ConnectionsDto | null;
  connectionsError: string;
  quality: QualityDto | null;
  qualityError: string;
  adapters: AdaptersDto | null;
  adaptersError: string;
  feedback: Feedback | null;
  busy: string;
  onSaveUpstream: (edit: {
    kind: string;
    host: string;
    port: number;
    fallbacks: string[];
    autoDetect: boolean;
    autoFollow: boolean;
  }) => Promise<boolean>;
  onSwitchUpstream: (target: { kind: string; host: string; port: number; label: string }) => void;
  switching: boolean;
  onDismissFeedback: () => void;
  onSaveRules: (rules: RuleDto[]) => Promise<boolean>;
  onExport: () => void;
  exporting: boolean;
  diag: DiagDto | null;
  diagError: string;
  onOpenRoot: () => void;
  onOpenSettings: () => void;
  onRetryRecovery: () => void;
  recovering: boolean;
  recoveryNote: string;
  onFeedback: (feedback: Feedback) => void;
  onRefresh: () => void;
}) {
  const { t } = useI18n();
  const [tab, setTab] = useState<DiagnosticsTab>(initialTab ?? "checks");
  const tabs: { id: DiagnosticsTab; label: MessageKey }[] = [
    { id: "checks", label: "zone.diag.checks" },
    { id: "upstream", label: "zone.diag.upstream" },
    { id: "connections", label: "zone.diag.connections" },
    { id: "rules", label: "zone.diag.rules" },
    { id: "quality", label: "zone.diag.quality" },
    { id: "adapters", label: "zone.diag.adapters" },
  ];

  return (
    <div>
      <div className="mb-4 flex flex-wrap items-center gap-2">
        <GhostButton onClick={onBack}>← {t("zone.diag.back")}</GhostButton>
        {tabs.map((item) => (
          <GhostButton
            key={item.id}
            onClick={() => setTab(item.id)}
            disabled={tab === item.id}
            title={t(item.label)}
          >
            {t(item.label)}
          </GhostButton>
        ))}
      </div>
      {tab === "checks" ? (
        <Checks
          checks={checks}
          checksError={checksError}
          snapshot={snapshot}
          config={config}
          onExport={onExport}
          exporting={exporting}
          diag={diag}
          diagError={diagError}
          onOpenRoot={onOpenRoot}
          onOpenSettings={onOpenSettings}
          onRetryRecovery={onRetryRecovery}
          recovering={recovering}
          recoveryNote={recoveryNote}
          diagnostics
          onOpenChecklist={onBack}
        />
      ) : null}
      {tab === "upstream" ? (
        <Upstream
          config={config}
          listeners={listeners}
          snapshot={snapshot}
          listenerError={listenersError}
          reloadSignal={reloadSignal}
          actions={{
            feedback,
            busy,
            ready: snapshot !== null && config !== null,
            onSaveUpstream,
            onSwitchUpstream,
            switching,
            onDismissFeedback,
          }}
        />
      ) : null}
      {tab === "connections" ? (
        <Connections
          data={connections}
          error={connectionsError}
          snapshot={snapshot}
          onFeedback={onFeedback}
          onRefresh={onRefresh}
          onOpenChecks={() => setTab("checks")}
        />
      ) : null}
      {tab === "rules" ? (
        <Rules report={feedback} onSave={onSaveRules} busy={busy === "rules"} />
      ) : null}
      {tab === "quality" ? <Quality data={quality} error={qualityError} /> : null}
      {tab === "adapters" ? <Adapters data={adapters} error={adaptersError} /> : null}
    </div>
  );
}

export type DiagnosticsTab = "checks" | "upstream" | "connections" | "rules" | "quality" | "adapters";
