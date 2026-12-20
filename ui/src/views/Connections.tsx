import { useMemo, useState } from "react";
import type { ConnectionsDto } from "../lib/ipc";
import { formatBytes, formatStamp } from "../lib/derive";
import { SearchBox, SectionLabel, Tag } from "../components/Primitives";

export function Connections({ data, error }: { data: ConnectionsDto | null; error: string }) {
  const [query, setQuery] = useState("");

  const processes = useMemo(() => {
    const list = data?.processes ?? [];
    const needle = query.trim().toLowerCase();
    if (needle.length === 0) return list;
    return list.filter((item) => item.process.toLowerCase().includes(needle));
  }, [data, query]);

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

  return (
    <div className="max-w-[820px]">
      <div className="flex items-center gap-4">
        <div className="flex items-baseline gap-2">
          <span className="text-[23px] font-semibold leading-none tracking-[-0.01em] tabular-nums text-ink">
            {data?.active ?? 0}
          </span>
          <span className="text-[11.5px] text-faint">active connections</span>
        </div>
        <div className="flex items-baseline gap-3 text-[11.5px] tabular-nums text-faint">
          <span>↓ {formatBytes(data?.downloadTotal ?? 0)}</span>
          <span>↑ {formatBytes(data?.uploadTotal ?? 0)}</span>
          <span>{data ? formatStamp(data.checkedAt) : ""}</span>
        </div>
        <div className="ml-auto w-[220px]">
          <SearchBox value={query} onChange={setQuery} placeholder="Search process / target / rule" />
        </div>
      </div>

      {error ? (
        <div className="mt-4 text-[11.5px] text-faint">{error}</div>
      ) : null}

      <div className="mt-8">
        <div className="flex items-baseline justify-between">
          <SectionLabel>By process</SectionLabel>
          <span className="text-[11px] tabular-nums text-faint">{processes.length} processes</span>
        </div>
        <div className="mt-1 grid grid-cols-[1fr_88px_88px_64px_76px] gap-3 border-b border-line px-2 pb-2 text-[11px] tracking-[0.04em] text-faint">
          <span>Process</span>
          <span className="text-right">↓</span>
          <span className="text-right">↑</span>
          <span className="text-right">Connections</span>
          <span className="text-right">Proxied</span>
        </div>
        {processes.map((item) => (
          <div
            key={item.process}
            className="reveal grid grid-cols-[1fr_88px_88px_64px_76px] items-center gap-3 px-2 py-1.5 text-[12.5px]"
          >
            <span className="truncate text-ink" title={item.process}>
              {item.process}
            </span>
            <span className="text-right tabular-nums text-muted">{formatBytes(item.download)}</span>
            <span className="text-right tabular-nums text-muted">{formatBytes(item.upload)}</span>
            <span className="text-right tabular-nums text-faint">{item.count}</span>
            <span className="flex items-center justify-end gap-1.5">
              {item.proxiedPct >= 100 ? (
                <Tag tone="info">100%</Tag>
              ) : item.proxiedPct <= 0 ? (
                <span className="text-[11.5px] text-faint">Direct</span>
              ) : (
                <span className="text-[11.5px] tabular-nums text-body">{item.proxiedPct}%</span>
              )}
            </span>
          </div>
        ))}
        {processes.length === 0 ? (
          <div className="px-2 py-3 text-[12px] text-faint">
            {error ? "controller unavailable" : query ? "no matching process" : "no active connections"}
          </div>
        ) : null}
      </div>

      <div className="mt-8">
        <div className="flex items-baseline justify-between">
          <SectionLabel>Connection detail</SectionLabel>
          <span className="text-[11px] tabular-nums text-faint">
            {rows.length} / {data?.rows.length ?? 0}  rows
          </span>
        </div>
        <div className="mt-1 grid grid-cols-[128px_1fr_104px_92px_80px_72px] gap-3 border-b border-line px-2 pb-2 text-[11px] tracking-[0.04em] text-faint">
          <span>Process</span>
          <span>Target</span>
          <span>Rule</span>
          <span>Outbound</span>
          <span className="text-right">↓</span>
          <span className="text-right">↑</span>
        </div>
        <div className="max-h-[46vh] overflow-y-auto">
          {rows.map((item, index) => (
            <div
              key={`${item.process}:${item.destination}:${index}`}
              className="reveal grid grid-cols-[128px_1fr_104px_92px_80px_72px] items-center gap-3 px-2 py-1.5 text-[12.5px]"
              title={`${item.destination} · ${item.outbound}`}
            >
              <span className="truncate text-muted">{item.process}</span>
              <span className="truncate tabular-nums text-ink">{item.destination}</span>
              <span className="truncate text-[11.5px] text-faint">{item.rule || "—"}</span>
              <span className="truncate text-[11.5px]">
                {item.outbound === "DIRECT" ? (
                  <span className="text-faint">Direct</span>
                ) : item.outbound === "REJECT" ? (
                  <span className="text-bad">REJECT</span>
                ) : (
                  <Tag tone="info" title={`proxied · ${item.outbound}`}>
                    {item.outbound}
                  </Tag>
                )}
              </span>
              <span className="text-right tabular-nums text-muted">{formatBytes(item.download)}</span>
              <span className="text-right tabular-nums text-faint">{formatBytes(item.upload)}</span>
            </div>
          ))}
          {rows.length === 0 ? (
            <div className="px-2 py-3 text-[12px] text-faint">{query ? "no matching connection" : "no connection detail"}</div>
          ) : null}
        </div>
      </div>
    </div>
  );
}
