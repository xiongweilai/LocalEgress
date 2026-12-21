/** Display derivations. Pure functions only, so a wrong sentence is a visible bug, not a hidden state. */
import type { AdapterDto, AdaptersDto, StatusSnapshot } from "./ipc";
import type { Translate } from "./i18n";

export type Tone = "ok" | "warn" | "bad" | "idle";

export const toneDot: Record<Tone, string> = {
  ok: "bg-ok",
  warn: "bg-warn",
  bad: "bg-bad",
  idle: "bg-[#D1D5DB]",
};

/** The single headline sentence of the overview. */
export function headline(
  input: {
    present: boolean;
    status: StatusSnapshot;
  },
  t: Translate,
): { tone: Tone; text: string } {
  const { present, status } = input;
  if (!present) return { tone: "idle", text: t("head.noSnapshot") };
  if (status.recoveryBlocked) return { tone: "warn", text: t("head.recoveryBlocked") };
  if (status.service === "recovery-required") return { tone: "warn", text: t("head.waitingRecovery") };
  if (status.service === "stopped") return { tone: "idle", text: t("head.serviceStopped") };
  const path = status.upstream ? t("head.upstreamRelay") : t("head.cnDirect");
  if (status.leasePhase.toUpperCase() === "ACTIVE") {
    return { tone: "ok", text: t("head.carrying", { path }) };
  }
  if (status.service === "starting") return { tone: "idle", text: t("head.starting", { path }) };
  return { tone: "idle", text: path };
}

/** Eight characters is enough to tell two leases apart on screen; the full id stays in the tooltip. */
export function shortLease(leaseId: string): string {
  if (!leaseId) return "—";
  return leaseId.length <= 8 ? leaseId : leaseId.slice(0, 8);
}

/**
 * The adapter whose address is the egress: the pinned physical one first, then the default route's.
 *
 * The tunnel is never an answer. With `auto-route` on, the default route *is* `Meta` (`198.18.0.1/30`), so
 * the old fallback printed the TUN's own address as "this machine IP" and "outbound adapter". A TUN or loopback adapter is
 * skipped everywhere here, whatever the status says.
 */
export function egressAdapter(adapters: AdaptersDto | null, status: StatusSnapshot): AdapterDto | null {
  if (!adapters) return null;
  const physical = (a: AdapterDto) => a.kind !== "tun" && a.kind !== "loopback";
  const list = adapters.adapters.filter(physical);
  const pinned = status.outboundInterface.trim();
  if (pinned.length > 0) {
    const found = list.find((a) => a.name === pinned);
    if (found) return found;
  }
  const byDefault = list.find((a) => a.isDefault);
  if (byDefault) return byDefault;
  return list.find((a) => a.isUp && a.ipv4.length > 0) ?? null;
}

export function withPrefix(adapter: AdapterDto | null): string {
  if (!adapter || adapter.ipv4.length === 0) return "—";
  return `${adapter.ipv4}/${adapter.prefixLen}`;
}

export function upstreamLabel(status: StatusSnapshot, t: Translate): string {
  if (status.activeUpstream.length > 0) return status.activeUpstream;
  return status.upstream ? t("derive.online") : t("derive.notRecorded");
}

/** `192.168.137.1:8899` from the snapshot, or the configured port when the listener is closed. */
export function hotspotEndpoint(status: StatusSnapshot, fallbackPort: number): string {
  if (status.hotspotProxy.length > 0) return status.hotspotProxy;
  if (status.hotspotCompat) return `192.168.137.1:${fallbackPort}`;
  return "";
}

/** `2026-12-20T19:48:17.64+08:00` or `2026-12-20 19:48:17` → `2026-12-20 19:48:17`. */
export function formatStamp(raw: string): string {
  if (!raw) return "";
  const parsed = new Date(raw.trim().replace(" ", "T"));
  if (Number.isNaN(parsed.getTime())) return raw;
  const pad = (value: number) => String(value).padStart(2, "0");
  return (
    `${parsed.getFullYear()}-${pad(parsed.getMonth() + 1)}-${pad(parsed.getDate())} ` +
    `${pad(parsed.getHours())}:${pad(parsed.getMinutes())}:${pad(parsed.getSeconds())}`
  );
}

export function relativeAge(stamp: string, t: Translate): string {
  if (!stamp) return "—";
  const parsed = Date.parse(stamp.replace(" ", "T"));
  if (Number.isNaN(parsed)) return stamp;
  const seconds = Math.max(0, Math.round((Date.now() - parsed) / 1000));
  if (seconds < 5) return t("derive.justNow");
  if (seconds < 60) return t("derive.secondsAgo", { n: seconds });
  if (seconds < 3600) return t("derive.minutesAgo", { n: Math.round(seconds / 60) });
  return t("derive.hoursAgo", { n: Math.round(seconds / 3600) });
}

/** `watcher.log` → service; the three names the contract defines. */
export function logLabel(name: string, t: Translate): string {
  switch (name) {
    case "watcher.log":
      return t("log.service");
    case "guard.log":
      return t("log.guard");
    case "upstream-switch.log":
      return t("log.upstream");
    default:
      return name;
  }
}

/**
 * What an adapter *is*. The R3 build printed "wired" for everything that was up, which called the TUN
 * device and the loopback interface wired — both of them are virtual, so the label comes from the kind
 * the Rust side derived, never from `isUp` alone.
 */
export function adapterKindLabel(
  kind: string,
  isUp: boolean,
  isWireless: boolean,
  t: Translate,
): string {
  switch (kind) {
    case "down":
      return t("derive.kind.down");
    case "tun":
      return t("derive.kind.tun");
    case "loopback":
      return t("derive.kind.loopback");
    case "hotspot":
      return t("derive.kind.hotspot");
    case "wireless":
      return t("derive.kind.wireless");
    case "ethernet":
      return t("derive.kind.ethernet");
    default:
      if (!isUp) return t("derive.kind.down");
      return isWireless ? t("derive.kind.wireless") : t("derive.kind.ethernet");
  }
}

/** The three presets the contract defines, in the order the segmented control shows them. */
export function presetOptions(t: Translate): { id: string; label: string }[] {
  return [
    { id: "global", label: t("preset.global") },
    { id: "cn-direct", label: t("preset.cnDirect") },
    { id: "direct", label: t("preset.direct") },
  ];
}

export function presetLabel(preset: string, t: Translate): string {
  const found = presetOptions(t).find((item) => item.id === preset);
  return found ? found.label : preset || "—";
}

/** Bytes as a person reads them: 1.4 MB, never 1439213. */
export function formatBytes(bytes: number): string {
  if (!Number.isFinite(bytes) || bytes <= 0) return "0 B";
  const units = ["B", "KB", "MB", "GB", "TB"];
  let value = bytes;
  let unit = 0;
  while (value >= 1024 && unit < units.length - 1) {
    value /= 1024;
    unit += 1;
  }
  const digits = value >= 100 || unit === 0 ? 0 : value >= 10 ? 1 : 2;
  return `${value.toFixed(digits)} ${units[unit]}`;
}

/** Bytes per second, for the live rate line. */
export function formatRate(bytesPerSecond: number): string {
  if (!Number.isFinite(bytesPerSecond) || bytesPerSecond <= 0) return "0 B/s";
  return `${formatBytes(bytesPerSecond)}/s`;
}

export function formatMillis(millis: number): string {
  if (!Number.isFinite(millis) || millis < 0) return "—";
  // A loopback handshake rounds to zero; "<1 ms" is the truth, "—" would read as "unknown".
  if (millis < 1) return "<1 ms";
  return millis >= 1000 ? `${(millis / 1000).toFixed(2)} s` : `${Math.round(millis)} ms`;
}

/** A country code is shown as a two-letter tag; anything unusual is passed through untouched. */
export function countryTag(value: string): string {
  return value.trim().toUpperCase().slice(0, 3);
}

/** The probe sentence, so the overview never invents one. */
export function probeTone(state: string): Tone {
  if (state === "ok") return "ok";
  if (state === "partial") return "warn";
  if (state === "failed") return "bad";
  return "idle";
}

