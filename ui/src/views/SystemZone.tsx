import type {
  AdaptersDto,
  ConfigDto,
  CoreInfoDto,
  DiagDto,
  ListenerDto,
  QualityDto,
  SnapshotDto,
} from "../lib/ipc";
import { useI18n } from "../lib/i18n";
import { SettingsZone } from "./SettingsZone";
import { Upstream } from "./Upstream";
import { Adapters } from "./Adapters";
import { CoreManagement } from "./CoreManagement";
import { Quality } from "./Quality";
import { ExportTools } from "./ExportTools";

type SettingsActions = Parameters<typeof SettingsZone>[0]["actions"];
type UpstreamActions = Parameters<typeof Upstream>[0]["actions"];

/**
 * v6.0 设置与系统 — one segment row, at most one level deep.
 *
 * `basics` (语言/主题/系统代理/自启/智能体兼容) is first because that is what people actually change;
 * the five tools behind it are the same components the 5.x build ran, minus the third navigation layer
 * that used to wrap them. `导出与日志` is three plain tool cards, not a subpage.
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
  onExport,
  exporting,
  diag,
  diagError,
  onOpenRoot,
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
  onExport: () => void;
  exporting: boolean;
  diag: DiagDto | null;
  diagError: string;
  onOpenRoot: () => void;
}) {
  const { t } = useI18n();

  const tabs: { id: SystemTab; label: string }[] = [
    { id: "basics", label: t("zone.nav.settings") },
    { id: "upstream", label: t("zone.sub.upstream") },
    { id: "adapters", label: t("zone.sub.adapters") },
    { id: "core", label: t("zone.nav.core") },
    { id: "quality", label: t("zone.sub.quality") },
    { id: "tools", label: t("zone.tools.title") },
  ];

  return (
    <div className="mx-auto max-w-[980px]">
      <div className="mb-4 atlas-seg" role="tablist">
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
          />
        ) : null}
        {systemTab === "quality" ? <Quality data={quality} error={qualityError} /> : null}
        {systemTab === "tools" ? (
          <ExportTools
            diag={diag}
            diagError={diagError}
            onExport={onExport}
            exporting={exporting}
            onOpenRoot={onOpenRoot}
            rootLabel={snapshot?.root ?? ""}
          />
        ) : null}
      </div>
    </div>
  );
}
