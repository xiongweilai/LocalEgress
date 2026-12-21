import { useI18n } from "../lib/i18n";
import type { MessageKey } from "../lib/i18n";

export type ViewId =
  | "overview"
  | "upstream"
  | "connections"
  | "rules"
  | "quality"
  | "adapters"
  | "checks"
  | "settings";

const items: { id: ViewId; label: MessageKey }[] = [
  { id: "overview", label: "nav.overview" },
  { id: "upstream", label: "nav.upstream" },
  { id: "connections", label: "nav.connections" },
  { id: "rules", label: "nav.rules" },
  { id: "quality", label: "nav.quality" },
  { id: "adapters", label: "nav.adapters" },
  { id: "checks", label: "nav.checks" },
  { id: "settings", label: "nav.settings" },
];

export function Sidebar({
  active,
  onSelect,
  root,
  version,
}: {
  active: ViewId;
  onSelect: (id: ViewId) => void;
  root: string;
  version: string | null;
}) {
  const { t } = useI18n();

  return (
    <nav className="flex w-[180px] shrink-0 flex-col bg-rail px-2 py-2.5">
      <div className="flex flex-col gap-0.5">
        {items.map((item) => {
          const isActive = item.id === active;
          return (
            <button
              key={item.id}
              type="button"
              onClick={() => onSelect(item.id)}
              className={[
                "flex h-9 items-center rounded-lg px-2.5 text-left text-[13px] transition-colors duration-150 ease-out",
                isActive ? "bg-white font-medium text-ink" : "reveal text-muted hover:text-ink",
              ].join(" ")}
            >
              {t(item.label)}
            </button>
          );
        })}
      </div>

      <div className="mt-auto px-2.5 pb-1">
        <div className="truncate text-[10.5px] leading-4 text-faint" title={root}>
          {root}
        </div>
        <div className="mt-1 text-[10.5px] tabular-nums text-faint">
          {version ? `v${version}` : t("nav.versionMissing")}
        </div>
      </div>
    </nav>
  );
}
