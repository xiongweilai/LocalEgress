/** Display derivations. Pure functions only, so a wrong sentence is a visible bug, not a hidden state. */
import type { AdapterDto, AdaptersDto, ConfigDto, StatusSnapshot } from "./ipc";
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
  /** The path the Overview already derived; absent means `status.upstream` decides. */
  path?: "upstream" | "direct",
): { tone: Tone; text: string } {
  const { present, status } = input;
  if (!present) return { tone: "idle", text: t("head.noSnapshot") };
  if (status.recoveryBlocked) return { tone: "warn", text: t("head.recoveryBlocked") };
  if (status.service === "recovery-required") return { tone: "warn", text: t("head.waitingRecovery") };
  if (status.service === "stopped") return { tone: "idle", text: t("head.serviceStopped") };
  if (status.followState === "follow-failed") {
    return { tone: "bad", text: t("up.followFailed", { target: status.followTarget }) };
  }
  const route = path ?? (status.upstream ? "upstream" : "direct");
  const routeLabel = route === "upstream" ? t("head.upstreamRelay") : t("head.cnDirect");
  if (status.leasePhase.toUpperCase() === "ACTIVE") {
    return { tone: "ok", text: t("head.carrying", { path: routeLabel }) };
  }
  if (status.service === "starting") return { tone: "idle", text: t("head.starting", { path: routeLabel }) };
  return { tone: "idle", text: routeLabel };
}

/**
 * The upstream auto-follow sentence, or `null` while idle. The service writes the state word and target;
 * the wording is localised here, so a plain English reason never leaks into the Chinese UI.
 */
export function followSentence(
  status: StatusSnapshot,
  t: Translate,
): { tone: Tone; text: string; detail: string } | null {
  switch (status.followState) {
    case "following":
      return { tone: "idle", text: t("up.followFollowing"), detail: status.followMessage };
    case "followed":
      return { tone: "ok", text: t("up.followed", { target: status.followTarget }), detail: "" };
    case "prompt":
      return { tone: "warn", text: t("up.followPrompt", { target: status.followTarget }), detail: "" };
    case "follow-failed":
      return {
        tone: "bad",
        text: t("up.followFailed", { target: status.followTarget }),
        detail: status.followMessage,
      };
    default:
      return null;
  }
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

/**
 * The upstream the config names, as `kind host:port`. Empty when the config was not read.
 *
 * This is the fallback for `activeUpstream`, not a second opinion: `status.json` is written by the service from
 * the same file, so the two agree after a hot-reload (the supervisor re-reads the file for exactly this).
 */
export function configuredUpstream(config: ConfigDto | null): string {
  if (!config || !config.present) return "";
  const host = config.upstreamHost.trim();
  if (host.length === 0 || config.upstreamPort <= 0) return "";
  return `${config.upstreamKind || "socks5"} ${host}:${config.upstreamPort}`;
}

/** The endpoint traffic actually leaves through: `status.activeUpstream` first, the config second. */
export function upstreamLabel(
  status: StatusSnapshot,
  config: ConfigDto | null,
  t: Translate,
): string {
  const named = status.activeUpstream.trim();
  if (named.length > 0) return named;
  const configured = configuredUpstream(config);
  if (configured.length > 0) return configured;
  return status.upstream ? t("derive.online") : t("derive.notRecorded");
}

/**
 * Whether the path is the upstream or direct — one answer for the headline and the Path card, so the two
 * cannot disagree.
 *
 * A paused session or the `direct` preset is always direct, even if a leftover upstream endpoint still
 * answers a socket probe. Only a proxy preset (`global` / `cn-direct`) with an upstream present can show
 * "走代理"; anything else — an unknown preset, or a proxy preset with no live endpoint — reads direct.
 *
 * `status.upstream` is the service's own TCP check of the endpoint it names. The second branch covers a
 * healthy tunnel on a preset that keeps the proxy group, where only the short socket probe failed:
 * calling that "direct" made the card contradict traffic leaving through the upstream.
 */
export function egressPath(
  status: StatusSnapshot,
  config: ConfigDto | null,
  preset: string,
  paused: boolean,
): "upstream" | "direct" {
  // The service is the thing that owns the TUN. If it is not running (stopped, RELEASING, recovery-required,
  // or a transitional state), nothing here can be carrying traffic through the upstream yet — the card must
  // not call it "走代理" on a stale probe.
  if (!serviceIsRunning(status.service)) return "direct";
  if (paused || preset === "direct") return "direct";
  const proxyPreset = preset === "global" || preset === "cn-direct";
  if (!proxyPreset) return "direct";
  if (status.upstream) return "upstream";
  const named = status.activeUpstream.trim();
  const configured = configuredUpstream(config);
  if (status.health && status.adapter && named.length > 0 && named === configured) {
    return "upstream";
  }
  return "direct";
}

/** True only when the snapshot says the service is actively running; every other word is a transitional or stopped state. */
export function serviceIsRunning(service: string): boolean {
  return service.trim().toLowerCase() === "running";
}

/**
 * Whether the polled config may re-seed the local draft. While the user has unsaved edits (`dirty`), an
 * arriving config snapshot must NOT overwrite the in-progress draft: the seed only runs on first load,
 * after discard, or after a successful save. A poll returning a fresh object must not clear the dirty state
 * or clobber an unfinished edit.
 */
export function shouldSeedDraft(config: ConfigDto | null, dirty: boolean): boolean {
  return config != null && !dirty;
}

/**
 * Whether an IPv4 address sits in the mihomo fake-ip pool `198.18.0.0/15`
 * (198.18.0.0 – 198.19.255.255). An agent SSRF guard often treats these as internal targets and blocks them.
 */
export function isFakeIpv4(ip: string): boolean {
  const parts = ip.trim().split(".");
  if (parts.length !== 4) return false;
  const nums = parts.map((part) => Number(part));
  if (nums.some((n) => !Number.isInteger(n) || n < 0 || n > 255)) return false;
  return nums[0] === 198 && (nums[1] === 18 || nums[1] === 19);
}

/**
 * Built-in AI / agent tool domains shipped with the client. Fixed and read-only: the user can only append
 * extra domains, and these stay active while compat mode is on. Kept in step with the Rust built-in set in
 * `le-core::config`.
 */
export const BUILTIN_AGENT_COMPAT_DOMAINS: string[] = [
  "+.claude.ai",
  "+.anthropic.com",
  "+.openai.com",
  "+.chatgpt.com",
  "+.oaistatic.com",
  "+.oaiusercontent.com",
  "+.gemini.google.com",
  "+.aistudio.google.com",
  "+.generativelanguage.googleapis.com",
  "+.perplexity.ai",
  "+.cursor.com",
  "+.cursor.sh",
  "+.grok.com",
  "+.x.ai",
  "+.githubcopilot.com",
  "+.huggingface.co",
  "+.poe.com",
];

/**
 * Two-label public suffixes a compat entry must never widen onto: `+.co.uk` would exempt every
 * British second-level domain from fake-ip, which is never what "append my agent domain" means.
 * Kept in step with the Rust set in `le-core::render`.
 */
const PUBLIC_SUFFIXES = new Set([
  "ac.uk", "co.uk", "gov.uk", "me.uk", "net.uk", "org.uk",
  "com.cn", "net.cn", "org.cn", "gov.cn", "com.tw", "org.tw", "net.tw",
  "com.hk", "org.hk", "net.hk", "com.au", "net.au", "org.au",
  "co.jp", "or.jp", "ne.jp", "co.kr", "or.kr", "com.br", "com.mx",
  "com.sg", "com.my", "co.in", "com.in", "co.nz", "com.ar", "com.co",
]);

/**
 * Strict label-level host validation, shared semantics with the Rust side: ASCII labels of
 * letters/digits/hyphens, no empty label, no leading/trailing hyphen, an alphabetic TLD, no IP
 * literal, no bare public suffix. Anything else is rejected and named, never silently dropped
 * or persisted where it can poison every later reload.
 */
export function isValidCompatHost(host: string): boolean {
  if (!host || host.length > 253) return false;
  if (PUBLIC_SUFFIXES.has(host)) return false;
  const labels = host.split(".");
  if (labels.length < 2) return false;
  for (const label of labels) {
    if (!label || label.length > 63) return false;
    if (!/^[a-z0-9](?:[a-z0-9-]*[a-z0-9])?$/.test(label)) return false;
  }
  const tld = labels[labels.length - 1];
  if (!/^[a-z]{2,}$/.test(tld)) return false;
  return true;
}

/**
 * Normalize one compat entry into the mihomo suffix wildcard `+.host`. Accepts a bare host, `*.host`,
 * `+.host`, or a full URL (scheme, userinfo, port and path stripped). A query or fragment without a
 * scheme (`claude.ai?x=1`) is a typo, not a URL, and is rejected. Returns `null` for anything that
 * fails strict host validation.
 */
export function normalizeCompatDomain(raw: string): string | null {
  let host = raw.trim().toLowerCase();
  if (!host) return null;
  const scheme = host.indexOf("://");
  const isUrl = scheme >= 0;
  if (isUrl) host = host.slice(scheme + 3);
  if (!isUrl && /[?#]/.test(host)) return null;
  host = host.split("/")[0].split("?")[0].split("#")[0];
  const at = host.lastIndexOf("@");
  if (at >= 0) host = host.slice(at + 1);
  host = host.split(":")[0];
  host = host.replace(/\.+$/, "");
  host = host.replace(/^[+*]\./, "");
  if (!isValidCompatHost(host)) return null;
  return `+.${host}`;
}

/** Split a pasted block and report both sides: valid normalized entries and the rejected raw pieces. */
export function validateCompatDomains(text: string): { valid: string[]; invalid: string[] } {
  const seen = new Set<string>();
  const valid: string[] = [];
  const invalid: string[] = [];
  for (const piece of text.split(/[\s,;]+/)) {
    if (!piece) continue;
    const norm = normalizeCompatDomain(piece);
    if (!norm) {
      invalid.push(piece);
    } else if (!seen.has(norm)) {
      seen.add(norm);
      valid.push(norm);
    }
  }
  return { valid, invalid };
}

/** Split a pasted block across newlines, commas, semicolons or whitespace, normalize each, de-duplicate. */
export function parseCompatDomains(text: string): string[] {
  return validateCompatDomains(text).valid;
}

/** Built-in set as normalized wildcards, for membership checks against raw or parsed entries. */
const BUILTIN_COMPAT_SET = new Set(BUILTIN_AGENT_COMPAT_DOMAINS);

/**
 * Drop entries that are already part of the fixed built-in set, and de-duplicate. The custom box must
 * never echo built-ins back as if the user only configured a handful; built-ins live in their own row.
 */
export function filterCustomCompatDomains(custom: string[] | undefined): string[] {
  const out: string[] = [];
  const seen = new Set<string>();
  for (const raw of custom ?? []) {
    const norm = normalizeCompatDomain(raw);
    if (!norm || BUILTIN_COMPAT_SET.has(norm)) continue;
    if (!seen.has(norm)) {
      seen.add(norm);
      out.push(norm);
    }
  }
  return out;
}

/** Built-in set plus the user's custom additions, de-duplicated. The built-ins are never overridden. */
export function compatDomainList(custom: string[] | undefined): string[] {
  const seen = new Set<string>();
  const out: string[] = [];
  for (const raw of [...BUILTIN_AGENT_COMPAT_DOMAINS, ...(custom ?? [])]) {
    const norm = normalizeCompatDomain(raw);
    if (!norm) continue;
    if (!seen.has(norm)) {
      seen.add(norm);
      out.push(norm);
    }
  }
  return out;
}

/**
 * Pick the hostname the verify-resolution button looks up: the user's first custom entry when one
 * exists (that is the domain they just added and want proven), otherwise claude.ai from the built-ins.
 * Verifying a built-in while the user is checking their own addition proves nothing about their entry.
 */
export function compatTestDomain(custom: string[] | undefined): string {
  for (const raw of custom ?? []) {
    const norm = normalizeCompatDomain(raw);
    if (norm && !BUILTIN_COMPAT_SET.has(norm)) return norm.replace(/^\+\./, "");
  }
  return "claude.ai";
}

/**
 * Draft transaction guard (4.0): every edit bumps a generation. A save captures the generation it
 * submitted; on success it may only clear `dirty` when no newer edit arrived while saving. Edits made
 * during the save stay dirty instead of being swallowed by the success callback.
 */
export function saveClearsDirty(submittedGeneration: number, currentGeneration: number): boolean {
  return submittedGeneration === currentGeneration;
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


/**
 * Status capsule state (4.0): one derivation, truth first. A stopped service, a missing snapshot or a
 * dead controller outranks "paused" — the capsule must never show the iced paused face while the
 * service is actually down. Paused only exists while the service runs; gold only when healthy.
 */
export function capsuleState(input: {
  present: boolean;
  service: string;
  controllerUp: boolean;
  paused: boolean;
  healthy: boolean;
}): "connected" | "paused" | "idle" {
  if (!input.present || !serviceIsRunning(input.service) || !input.controllerUp) return "idle";
  if (input.paused) return "paused";
  return input.healthy ? "connected" : "idle";
}
