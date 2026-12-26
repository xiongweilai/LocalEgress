import { useState } from "react";
import type { AdaptersDto } from "../lib/ipc";
import { adapterKindLabel } from "../lib/derive";
import { useI18n } from "../lib/i18n";
import type { Translate } from "../lib/i18n";
import { Dot, SectionLabel, Tag } from "../components/Primitives";

type AdapterRow = NonNullable<AdaptersDto["adapters"]>[number];

export function Adapters({ data, error }: { data: AdaptersDto | null; error: string }) {
  const { t } = useI18n();
  const route = data?.defaultRoute ?? null;
  const rows = data?.adapters ?? [];
  const [downOpen, setDownOpen] = useState(false);
  const upRows = rows.filter((adapter) => adapter.isUp);
  const downRows = rows.filter((adapter) => !adapter.isUp);

  const renderRow = (adapter: AdapterRow) => (
    <div
      key={adapter.ifIndex}
      className="reveal grid grid-cols-[1fr_64px_150px_130px_64px_76px] items-center gap-3 px-2 py-2"
      title={adapter.description}
    >
      <div className="flex min-w-0 items-center gap-2">
        <span className={`truncate text-[13px] ${adapter.isUp ? "text-ink" : "text-faint"}`}>
          {adapter.name}
        </span>
        {adapter.isDefault ? <Tag tone="neutral">{t("ad.default")}</Tag> : null}
        {adapter.isHotspot ? <Tag tone="warn">{t("ad.hotspot")}</Tag> : null}
      </div>
      <span className="truncate text-[11.5px] text-muted">
        {adapterTypeLabel(adapter.kind, adapter.isUp, adapter.isWireless, t)}
      </span>
      <span className="truncate text-[12.5px] tabular-nums text-muted">
        {adapter.ipv4 ? `${adapter.ipv4}/${adapter.prefixLen}` : "—"}
      </span>
      <span className="truncate text-[12.5px] tabular-nums text-muted">{adapter.gateway || "—"}</span>
      <span className="text-right text-[12.5px] tabular-nums text-faint">{adapter.ifIndex}</span>
      <span className="flex items-center gap-1.5 text-[11.5px] text-faint">
        <Dot tone={adapter.isUp ? "ok" : "idle"} size={6} />
        {adapter.isUp ? t("ad.up") : t("ad.down")}
      </span>
    </div>
  );

  return (
    <div className="mx-auto max-w-[920px]">
      <section className="card">
        <div className="flex items-baseline gap-2.5 mb-3">
          <SectionLabel>{t("ad.defaultRoute")}</SectionLabel>
          <span className="text-[12.5px] tabular-nums text-ink">
            {route ? `${route.gateway} · /${route.prefixLen}` : t("ad.notRead")}
          </span>
          <span className="text-[11.5px] text-faint">
            {route
              ? t("ad.dev", {
                  name: route.adapter || `#${route.interfaceIndex}`,
                  n: route.interfaceIndex,
                })
              : ""}
          </span>
        </div>

        <div className="grid grid-cols-[1fr_64px_150px_130px_64px_76px] gap-3 px-2 pb-1.5 text-[11px] tracking-[0.04em] text-faint">
          <span>{t("ad.colAdapter")}</span>
          <span>{t("ad.colType")}</span>
          <span>IPv4</span>
          <span>{t("ad.colGateway")}</span>
          <span className="text-right">ifIndex</span>
          <span>{t("ad.colLink")}</span>
        </div>

        {upRows.map(renderRow)}

        {downRows.length > 0 ? (
          <button
            type="button"
            onClick={() => setDownOpen((value) => !value)}
            aria-expanded={downOpen}
            className="mt-1 flex w-full items-center gap-1.5 px-2 py-1.5 text-left text-[11.5px] text-faint hover:text-ink"
          >
            <span>{downOpen ? "▾" : "▸"}</span>
            {t("ad.downGroup", { n: downRows.length })}
          </button>
        ) : null}
        {downOpen ? downRows.map(renderRow) : null}

        {rows.length === 0 ? (
          <div className="px-2 py-3 text-[12px] text-faint">{error || t("ad.noAdapters")}</div>
        ) : null}

        <div className="mt-3 flex items-center gap-2 border-t border-line pt-3 text-[11.5px] text-faint">
          <Dot tone={data?.hotspot ? "warn" : "idle"} size={6} />
          {data?.hotspot
            ? t("ad.hotspotAdapter", { name: data.hotspot })
            : t("ad.noHotspot")}
        </div>
      </section>
    </div>
  );
}

/**
 * The Type column answers "what kind of interface is this", so a disabled wireless adapter still reads
 * wireless (its link state is the Link column's job) and a virtual adapter never reads wired.
 */
function adapterTypeLabel(kind: string, isUp: boolean, isWireless: boolean, t: Translate): string {
  if (kind === "down") return isWireless ? t("derive.kind.wireless") : t("derive.kind.ethernet");
  return adapterKindLabel(kind, isUp, isWireless, t);
}
