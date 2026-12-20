import type { AdaptersDto } from "../lib/ipc";
import { adapterKindLabel } from "../lib/derive";
import { Dot, SectionLabel, Tag } from "../components/Primitives";

export function Adapters({ data, error }: { data: AdaptersDto | null; error: string }) {
  const route = data?.defaultRoute ?? null;
  const rows = data?.adapters ?? [];

  return (
    <div className="max-w-[820px]">
      <div className="flex items-baseline gap-2.5">
        <SectionLabel>Default route</SectionLabel>
        <span className="text-[12.5px] tabular-nums text-ink">
          {route ? `${route.gateway} · /${route.prefixLen}` : "not read"}
        </span>
        <span className="text-[11.5px] text-faint">
          {route ? `dev ${route.adapter || `#${route.interfaceIndex}`} (ifIndex ${route.interfaceIndex})` : ""}
        </span>
      </div>

      <div className="mt-8 grid grid-cols-[1fr_64px_150px_130px_64px_76px] gap-3 px-2 pb-1.5 text-[11px] tracking-[0.04em] text-faint">
        <span>Adapter</span>
        <span>Type</span>
        <span>IPv4</span>
        <span>Gateway</span>
        <span className="text-right">ifIndex</span>
        <span>Link</span>
      </div>

      {rows.map((adapter) => (
        <div
          key={adapter.ifIndex}
          className="reveal grid grid-cols-[1fr_64px_150px_130px_64px_76px] items-center gap-3 px-2 py-2"
          title={adapter.description}
        >
          <div className="flex min-w-0 items-center gap-2">
            <span className={`truncate text-[13px] ${adapter.isUp ? "text-ink" : "text-faint"}`}>
              {adapter.name}
            </span>
            {adapter.isDefault ? <Tag tone="neutral">Default</Tag> : null}
            {adapter.isHotspot ? <Tag tone="warn">Hotspot</Tag> : null}
          </div>
          <span className="truncate text-[11.5px] text-muted">
            {adapterTypeLabel(adapter.kind, adapter.isUp, adapter.isWireless)}
          </span>
          <span className="truncate text-[12.5px] tabular-nums text-muted">
            {adapter.ipv4 ? `${adapter.ipv4}/${adapter.prefixLen}` : "—"}
          </span>
          <span className="truncate text-[12.5px] tabular-nums text-muted">{adapter.gateway || "—"}</span>
          <span className="text-right text-[12.5px] tabular-nums text-faint">{adapter.ifIndex}</span>
          <span className="flex items-center gap-1.5 text-[11.5px] text-faint">
            <Dot tone={adapter.isUp ? "ok" : "idle"} size={6} />
            {adapter.isUp ? "Up" : "Down"}
          </span>
        </div>
      ))}

      {rows.length === 0 ? (
        <div className="px-2 py-3 text-[12px] text-faint">{error || "no adapters read"}</div>
      ) : null}

      <div className="mt-8 flex items-center gap-2 text-[11.5px] text-faint">
        <Dot tone={data?.hotspot ? "warn" : "idle"} size={6} />
        {data?.hotspot ? `hotspot adapter ${data.hotspot} · 192.168.137.0/24` : "no 192.168.137.x hotspot adapter detected"}
      </div>
    </div>
  );
}

/**
 * The Type column answers "what kind of interface is this", so a disabled wireless adapter still reads
 * wireless (its link state is the Link column's job) and a virtual adapter never reads wired.
 */
function adapterTypeLabel(kind: string, isUp: boolean, isWireless: boolean): string {
  if (kind === "down") return isWireless ? "wireless" : "wired";
  return adapterKindLabel(kind, isUp, isWireless);
}
