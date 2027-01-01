/** Display derivations. Pure functions only, so a wrong sentence is a visible bug, not a hidden state. */
import type {
  AdapterDto,
  AdaptersDto,
  AuditReport,
  AuditStatus,
  ConfigDto,
  ProbeId,
  ProbeResult,
  LiveSample,
  SnapshotDto,
  StatusSnapshot,
  Verdict,
} from "./ipc";
import type { MessageKey, Translate } from "./i18n";

export type Tone = "ok" | "warn" | "bad" | "idle";

/**
 * What a submitted recovery actually produced, read back from a fresh snapshot.
 *
 * "submitted" alone is not an outcome: 2.2.15 printed it and stopped, so a recovery refused by a leftover
 * device read exactly like one that healed. Only these three readings are honest, and the healthy one is
 * the service's own verdict (`status.health`), never the mere absence of a blocked reason.
 */
export function recoveryOutcome(status: StatusSnapshot, t: Translate): string {
  if (status.health) return t("app.recoveryOk");
  if (status.recoveryBlocked) {
    return t("app.recoveryBlocked", {
      reason: status.recoveryBlockedReason || status.lastError || status.service,
    });
  }
  return t("app.recoveryPending", { state: status.lastError || status.service || "unknown" });
}

export const toneDot: Record<Tone, string> = {
  ok: "bg-ok",
  warn: "bg-warn",
  bad: "bg-bad",
  idle: "bg-[#D1D5DB]",
};

// ---------------------------------------------------------------------------
// the thunder check (2.3.0) — every sentence below reads `status.audit` only
// ---------------------------------------------------------------------------

/** The seven probes in table order; the service's report already comes in this order, this is the fallback. */
export const PROBE_ORDER: ProbeId[] = ["p1", "p2", "p3", "p4", "p5", "p6", "p7"];

/**
 * The sentinel probes (R1 / U9, decided 2026-12-29): P3 only ever *proves a leak*. On a clean machine its
 * expected reading is `untested(owner-unverified)`, so that reading must never be counted as a probe that
 * "could not be measured" against the pass — and it must never be shown as one either: the row stays, the
 * verdict stays honest. A sentinel `leak` keeps full weight.
 */
export const SENTINEL_PROBES: ProbeId[] = ["p3"];

export function isSentinelProbe(id: ProbeId): boolean {
  return SENTINEL_PROBES.includes(id);
}

/** Probes that came back `untested` and are not sentinels: the ones that really dent the gold claim. */
function untestedBeyondSentinels(report: AuditReport | null | undefined): number {
  return (report?.probes ?? []).filter((probe) => probe.verdict === "untested" && !isSentinelProbe(probe.probe))
    .length;
}

/** True when the sentinel itself came back `untested` — the state the table explains instead of hiding. */
export function sentinelUntested(report: AuditReport | null | undefined): boolean {
  return (report?.probes ?? []).some((probe) => probe.probe === "p3" && probe.verdict === "untested");
}

export function auditState(status: StatusSnapshot | null | undefined): AuditStatus | null {
  const audit = status?.audit;
  return audit && audit.state.length > 0 ? audit : null;
}

/**
 * T2.1/T2.2 (2.3.1): the audit owns the machine and no tunnel exists **by design**.
 *
 * In standby there is no core and no TUN because the audit has not been told to take over — the old check
 * table used to print that as red "controller not answering / no core / TUN missing" faults, and the recovery
 * button next to them meant "take over" here and "re-heal the tunnel" in an audit-off install. One predicate
 * decides every one of those readings, so the two areas cannot disagree.
 *
 * A `tun-start-failed` snapshot is **not** standby: something was spawned and did fail, and that stays red.
 */
export function auditStandby(status: StatusSnapshot | null | undefined): boolean {
  if (!status) return false;
  if (!auditState(status)) return false;
  if (tunStartFailed(status)) return false;
  if (status.adapter) return false;
  return serviceIsRunning(status.service) || status.service.trim().toLowerCase() === "starting";
}

/** The check rows that describe a tunnel, which standby makes expected blanks rather than faults. */
export const STANDBY_CHECK_IDS: string[] = ["controller", "core", "tun", "recovery"];

/** T2.2: a standby row keeps its place and loses only the red, never the fact that it is empty. */
export function standbyTone<T extends Tone | "unknown">(id: string, tone: T, standby: boolean): T | Tone {
  if (!standby) return tone;
  return STANDBY_CHECK_IDS.includes(id) ? "idle" : tone;
}

/**
 * T2.1 (option b): in standby the old recovery entry **is** the patch chain. This returns the item that chain
 * would offer — j4.1 for the IPv6 leak, j4.3 for the dead proxy residue — and `""` when there is nothing this
 * build can patch, which the window must say instead of offering a button that does nothing.
 *
 * `v6Tunnel` is the core's own reading (`config.ipv6`): 2.3.1 field, 07:43, showed why it has to gate j4.1.
 * The takeover started a v4-only tunnel, the re-check still read `p2 leak`, and the service honestly rolled the
 * patch back — after deleting and recreating the shared `Meta` adapter. Offering that button for a leak the
 * tunnel cannot carry is a loop that costs the user's other VPN adapter every time it is clicked.
 */
export function standbyPatch(audit: AuditStatus | null | undefined, v6Tunnel = false): string {
  const leaks = new Set(
    (audit?.last?.probes ?? []).filter((probe) => probe.verdict === "leak").map((probe) => probe.probe),
  );
  if (leaks.has("p2") && v6Tunnel) return "j4.1";
  if (leaks.has("p6")) return "j4.3";
  return "";
}

/** True when the only thing the patch chain would have offered was j4.1 and the tunnel cannot carry v6. */
export function standbyPatchCannotCarryV6(
  audit: AuditStatus | null | undefined,
  v6Tunnel: boolean,
): boolean {
  if (v6Tunnel) return false;
  const leaks = (audit?.last?.probes ?? []).filter((probe) => probe.verdict === "leak");
  return leaks.some((probe) => probe.probe === "p2") && !leaks.some((probe) => probe.probe === "p6");
}

/** T3.2: the recorded first sighting of a leak row, matched on the evidence it displays. */
export function knownLeakOf(
  audit: AuditStatus | null | undefined,
  probe: ProbeResult,
): { firstSeen: string } | null {
  const found = (audit?.knownLeaks ?? []).find(
    (known) => known.probe === probe.probe && known.evidence === probe.evidence,
  );
  return found ? { firstSeen: found.firstSeen } : null;
}

/**
 * T3.4: the WebRTC reading in a sentence a person can act on. The evidence carries `public=` and `exit=`;
 * the sentence says what those two addresses mean, because `exit-mismatch` alone is a term, not a consequence.
 */
export function webrtcLeakSentence(evidence: string, t: Translate): string {
  const publicIp = /public=([^;]+)/.exec(evidence)?.[1] ?? "—";
  const exit = /exit=([^;]+)/.exec(evidence)?.[1] ?? "—";
  return t("audit.p5Note", { public: publicIp, exit });
}

/**
 * G5 status overview: the five-state capsule is a *projection* of `status.audit`.
 *
 * Nothing here computes a verdict of its own: the audit's state word, its tier and its expiry flag are
 * the only inputs. `gold` is true only for a finished seven-pass report (auditGold), so "金色只给真通过".
 */
export type ZoneState = "safe" | "partial" | "checking" | "leak" | "down" | "unknown";

/**
 * 6.1.0: the temporary public-IPv6 block is on because we are the ones carrying a v4-only tunnel.
 *
 * The service owns the word (`takeover.ipv6Guard`): `blocked` only after the firewall rule was really
 * installed, `off` when the tunnel carries v6 itself. The window never infers it from "taken-over" — a
 * takeover whose rule failed must not be described as blocked.
 */
export function publicV6Guarded(status: StatusSnapshot | null | undefined): boolean {
  const takeover = status?.takeover;
  if (!takeover) return false;
  return takeover.ipv6Guard === "blocked" && takeover.phase === "taken-over";
}

/**
 * 6.1.0: the one reading the block itself explains.
 *
 * A `p2` leak names a direct-IPv6 path. With the public space blocked that path cannot complete, so the
 * hero must not keep offering "untick TCP/IPv6 on the adapter" for a fix we already applied — while the
 * check table keeps the row and its own verdict. Only a lone `p2` is covered: a leak beside it
 * (`p7`, `p3`, …) is somebody else's problem and stays visible.
 */
export function guardCoveredLeak(leakIds: string[], guarded: boolean): boolean {
  return guarded && leakIds.length === 1 && leakIds[0] === "p2";
}

/**
 * The same question asked of a whole snapshot, for the title-bar orb: the one `p2` leak a guarded takeover
 * itself explains. Every other zone word (leak beside it, upstream down, checking) stays the orb's own.
 */
export function guardCoversLeaks(status: StatusSnapshot | null | undefined): boolean {
  if (!publicV6Guarded(status)) return false;
  const report = auditState(status)?.last ?? null;
  const ids = auditRows(report)
    .filter((row) => row.verdict === "leak")
    .map((row) => row.id);
  return guardCoveredLeak(ids, true);
}

export function statusZoneState(status: StatusSnapshot | null | undefined): {
  key: ZoneState;
  tone: Tone;
  gold: boolean;
} {
  const audit = auditState(status);
  if (!audit) return { key: "unknown", tone: "idle", gold: false };
  switch (audit.state) {
    case "checking":
      return { key: "checking", tone: "idle", gold: false };
    case "patching":
      return { key: "checking", tone: "warn", gold: false };
    case "leak-found":
      return { key: "leak", tone: "bad", gold: false };
    case "upstream-down":
      return { key: "down", tone: "bad", gold: false };
    case "passed":
      if (audit.expired) return { key: "partial", tone: "warn", gold: false };
      return audit.last?.tier === "passed"
        ? { key: "safe", tone: "ok", gold: true }
        : { key: "partial", tone: "warn", gold: false };
    default:
      return { key: "unknown", tone: "idle", gold: false };
  }
}

/** The overview's one sentence: the audit's own sentence when it is active, else the service headline. */
export function zoneConclusion(status: StatusSnapshot | null | undefined, t: Translate): { tone: Tone; text: string } {
  const auditSentenceText = auditSentence(status, t);
  if (auditSentenceText) return auditSentenceText;
  return headline({ present: status !== null && status !== undefined, status: status ?? ({} as StatusSnapshot) }, t, status?.upstream ? "upstream" : "direct");
}

/** The gold claim: a report that finished, had no untested probe and has not expired. */
export function auditGold(status: StatusSnapshot | null | undefined): boolean {
  const audit = auditState(status);
  if (!audit || audit.state !== "passed" || audit.expired) return false;
  return audit.last?.tier === "passed";
}

/** `probe 3 of 7` arrives as the service's `message`; the number is the only part the view needs. */
export function probeProgress(message: string): number {
  const found = /probe\s+(\d+)\s*\/\s*7/i.exec(message);
  return found ? Number(found[1]) : 0;
}

export function verdictTone(verdict: Verdict): Tone {
  if (verdict === "pass") return "ok";
  if (verdict === "leak") return "bad";
  return "warn";
}

/** The overview headline for whichever audit state the service is in; `null` when the audit is off. */
export function auditSentence(
  status: StatusSnapshot | null | undefined,
  t: Translate,
): { tone: Tone; text: string } | null {
  const audit = auditState(status);
  if (!audit) return null;
  switch (audit.state) {
    case "checking":
      if (audit.phase === "waiting-upstream") {
        return { tone: "idle", text: t("head.auditWaiting", { n: audit.waitingSeconds }) };
      }
      if (audit.phase === "probing") {
        return { tone: "idle", text: t("head.auditProbing", { n: probeProgress(audit.message) || 1 }) };
      }
      return { tone: "idle", text: t("audit.checking") };
    case "passed": {
      const tier = audit.last?.tier ?? null;
      if (audit.expired) return { tone: "warn", text: t("head.auditStale") };
      if (tier === "passed") return { tone: "ok", text: t("head.auditPassed") };
      return { tone: "warn", text: t("head.auditPartial", { n: untestedBeyondSentinels(audit.last) }) };
    }
    case "leak-found":
      return {
        tone: "bad",
        text: t("head.auditLeaks", { n: audit.last?.probes.filter((p) => p.verdict === "leak").length ?? 0 }),
      };
    case "patching":
      return { tone: "warn", text: t("head.auditPatching", { item: audit.patchItem || "—" }) };
    case "upstream-down":
      return { tone: "bad", text: t("head.auditUpstreamDown") };
    default:
      return null;
  }
}

/** One row of the check table: the probe, its verdict, the readings and how long it took. */
export function auditRows(report: AuditReport | null | undefined): {
  id: ProbeId;
  verdict: Verdict | null;
  evidence: string;
  millis: number;
  path: string;
  /** A sentinel keeps its row and its honest verdict; the view labels what the reading can and cannot prove. */
  sentinel: boolean;
}[] {
  const byId = new Map<ProbeId, ProbeResult>();
  for (const probe of report?.probes ?? []) byId.set(probe.probe, probe);
  return PROBE_ORDER.map((id) => {
    const probe = byId.get(id);
    const evidence = probe ? [probe.evidence, probe.reason ? `reason=${probe.reason}` : ""].filter(Boolean).join(";") : "";
    return {
      id,
      verdict: probe?.verdict ?? null,
      evidence,
      millis: probe?.millis ?? 0,
      path: probe?.path ?? "none",
      sentinel: isSentinelProbe(id),
    };
  });
}

/** The one-line conclusion under the table. */
export function auditTierText(report: AuditReport | null | undefined, t: Translate): string {
  if (!report || !report.tier) return t("audit.noResult");
  const leaks = report.probes.filter((probe) => probe.verdict === "leak").length;
  const untested = untestedBeyondSentinels(report);
  switch (report.tier) {
    case "passed":
      return t("audit.tier.passed");
    case "passed-with-untested":
      // G5: fixed wording "检查完成 · N 项未测" — the check finished, N probes were not measured.
      return t("audit.tier.passed-with-untested", { n: untested });
    case "leak-found":
      return t("audit.tier.leak-found", { n: leaks });
    default:
      return t("audit.tier.upstream-down");
  }
}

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
  // Order matters: a core that answers the controller but never created its tunnel is neither healthy nor a
  // generic recovery problem, and the lease can still be ACTIVE, so this must sit ahead of the carrying branch.
  if (tunStartFailed(status)) return { tone: "bad", text: t("head.tunStartFailed") };
  // The audit owns the sentence whenever it is active: in standby there is no tunnel to describe, and the
  // service's own verdict is what the user came for.
  const audit = auditSentence(status, t);
  if (audit) return audit;
  // Same reason, one step earlier: a `running` service whose adapter is down is a core carrying nothing. The
  // lease stays ACTIVE across a failed restart, so without this the green "carrying traffic" pill outlives
  // the tunnel itself — the field screenshot showed "0 connections · exit IP unreachable" under it.
  if (tunnelNotServing(status)) return { tone: "warn", text: t("head.tunNotServing") };
  if (status.recoveryBlocked) return { tone: "warn", text: t("head.recoveryBlocked") };
  if (status.service === "recovery-required") return { tone: "warn", text: t("head.waitingRecovery") };
  if (status.service === "stopped") return { tone: "idle", text: t("head.serviceStopped") };
  if (status.followState === "follow-failed") {
    return { tone: "bad", text: t("up.followFailed", { target: status.followTarget }) };
  }
  const route = path ?? (status.upstream ? "upstream" : "direct");
  const routeLabel = route === "upstream" ? t("head.upstreamRelay") : t("head.cnDirect");
  // The golden pill is a claim about traffic. It needs the service's own end-to-end verdict, not only a lease.
  if (status.leasePhase.toUpperCase() === "ACTIVE" && status.health) {
    return { tone: "ok", text: t("head.carrying", { path: routeLabel }) };
  }
  if (status.leasePhase.toUpperCase() === "ACTIVE") {
    return { tone: "warn", text: t("head.notHealthy", { path: routeLabel }) };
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

/** The service word the supervisor writes when the controller answers but the TUN adapter never came up. */
export const TUN_START_FAILED = "tun-start-failed";

/** True when the snapshot's own state word says the tunnel never took over. */
export function tunStartFailed(status: StatusSnapshot): boolean {
  return status.service.trim().toLowerCase() === TUN_START_FAILED;
}

/**
 * Traffic cannot reach the core even though it may be alive: either the supervisor recorded a failed TUN
 * start, or the service claims to run while the adapter is down outside hotspot mode. Used to replace the
 * flat "nothing active right now" sentence with the real reason no connection ever appears.
 */
export function tunnelNotServing(status: Pick<StatusSnapshot, "service" | "adapter" | "hotspotCompat">): boolean {
  if (status.hotspotCompat) return false;
  if (status.service.trim().toLowerCase() === TUN_START_FAILED) return true;
  return serviceIsRunning(status.service) && !status.adapter;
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
 * Normalize one compat entry into the mihomo suffix wildcard `+.host`. Accepts a bare host, `*.host`, or
 * `+.host`; strips scheme, path, userinfo, port and trailing dots. Returns `null` for an empty or malformed
 * entry so a typo can never widen the filter onto the whole public suffix space.
 */
export function normalizeCompatDomain(raw: string): string | null {
  let host = raw.trim().toLowerCase();
  if (!host) return null;
  const scheme = host.indexOf("://");
  if (scheme >= 0) host = host.slice(scheme + 3);
  host = host.replace(/^\/+/, "").replace(/\/+$/, "");
  host = host.split("/")[0];
  const at = host.lastIndexOf("@");
  if (at >= 0) host = host.slice(at + 1);
  host = host.split(":")[0];
  host = host.replace(/\.+$/, "");
  host = host.replace(/^[+*]\./, "");
  if (!host || !host.includes(".") || /\s/.test(host)) return null;
  return `+.${host}`;
}

/** Split a pasted block across newlines, commas, semicolons or whitespace, normalize each, de-duplicate. */
export function parseCompatDomains(text: string): string[] {
  const seen = new Set<string>();
  const out: string[] = [];
  for (const piece of text.split(/[\s,;]+/)) {
    const norm = normalizeCompatDomain(piece);
    if (norm && !seen.has(norm)) {
      seen.add(norm);
      out.push(norm);
    }
  }
  return out;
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
    const norm = normalizeCompatDomain(raw) ?? raw;
    if (!seen.has(norm)) {
      seen.add(norm);
      out.push(norm);
    }
  }
  return out;
}

/**
 * Pick the hostname the verify-resolution button looks up: the first entry of the effective list, with the
 * wildcard prefix, scheme, userinfo and port stripped. Falls back to claude.ai.
 */
export function compatTestDomain(domains: string[] | undefined): string {
  const first = normalizeCompatDomain((domains ?? [])[0] ?? "");
  return first ? first.replace(/^[+*]\./, "") : "claude.ai";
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

// ---------------------------------------------------------------------------
// v6.1.3 — live service state, stale snapshots and the bounded takeover driver
// ---------------------------------------------------------------------------

/** Time-of-day (`HH:MM:SS`) of the snapshot; the date is deliberately left out of the short banner. */
export function snapshotClock(snapshot: SnapshotDto | null | undefined): string {
  const raw = snapshot?.status?.time?.trim() ?? "";
  const match = /(\d{2}:\d{2}:\d{2})/.exec(raw);
  return match ? match[1] : "—";
}

/**
 * The banner that outranks `audit.state === "checking"` and the old `service` word. A stopped service
 * cannot be checking, probing or taken over, no matter what the last status.json says.
 */
export function serviceStoppedHeadline(
  snapshot: SnapshotDto | null | undefined,
  t: Translate,
): string | null {
  if (!snapshot || snapshot.serviceRunning) return null;
  return t("bento.head.serviceStopped", { time: snapshotClock(snapshot) });
}

/** The title-bar orb reads the live SCM answer first: a stopped service is grey, never green. */
export function titleOrbTone(
  snapshot: SnapshotDto | null | undefined,
): "safe" | "bad" | "idle" | "stopped" | "warn" {
  if (!snapshot || !snapshot.serviceRunning) return "stopped";
  const status = snapshot.status ?? null;
  const zone = statusZoneState(status);
  // v6.1.4: a taken-over claim whose evidence chain (adapter, route ownership, verify ok) disagrees is
  // amber, never green — the bottom warning and the top mark must tell the same story.
  if (takeoverEvidenceDegraded(status)) return "warn";
  if (guardCoversLeaks(status)) return "safe";
  if (zone.key === "leak" || zone.key === "down") return "bad";
  if (status?.takeover?.phase === "taken-over") return "safe";
  if (zone.key === "safe") return "safe";
  return "idle";
}

/** Blocks takeover/release before the old strong-kill offer can open a modal over a dead service. */
export function takeoverServiceGate(
  snapshot: SnapshotDto | null | undefined,
  t: Translate,
): string | null {
  if (!snapshot?.serviceRunning) return t("ov.serviceNotRunning");
  return null;
}

/** Signature of the fields the post-kill driver actually reacts to; unchanged means no epoch bump. */
export function snapshotDriveSignature(snapshot: SnapshotDto | null | undefined): string {
  if (!snapshot) return "";
  return [
    snapshot.status?.takeover?.phase ?? "",
    snapshot.status?.audit?.kill?.state ?? "",
    snapshot.status?.time ?? "",
    snapshot.serviceRunning ? "1" : "0",
  ].join("|");
}

export const TAKEOVER_DRIVE_MAX_MS = 30000;
export const TAKEOVER_DRIVE_UNCHANGED_MS = 7000;
export const TAKEOVER_DRIVE_MAX_FAILURES = 3;

export type TakeoverDriveExit =
  | "service-stopped"
  | "snapshot-failed"
  | "unchanged"
  | "timeout";

/**
 * Pure exit decision for `driveTakeoverAfterKill()`. Order matters: a dead service is reported before
 * anything else, repeated snapshot failures break out after three tries, a pending request with a
 * completely frozen snapshot exits after seven seconds, and thirty seconds stays the hard ceiling.
 */
export function takeoverDriveExit(input: {
  serviceRunning: boolean;
  failures: number;
  elapsedMs: number;
  unchangedMs: number;
  requestPending: boolean;
}): TakeoverDriveExit | null {
  if (!input.serviceRunning) return "service-stopped";
  if (input.failures >= TAKEOVER_DRIVE_MAX_FAILURES) return "snapshot-failed";
  if (input.requestPending && input.unchangedMs >= TAKEOVER_DRIVE_UNCHANGED_MS) return "unchanged";
  if (input.elapsedMs >= TAKEOVER_DRIVE_MAX_MS) return "timeout";
  return null;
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
 * I1: j4.8's result words, spelled out rather than interpolated — the i18n table is typed, so a literal key
 * that does not exist is a compile error instead of a raw key on screen.
 */
export function killResultKey(result: string): MessageKey {
  if (result === "ok") return "ck.killResult.ok";
  if (result === "rolled-back") return "ck.killResult.rolled-back";
  if (result === "rollback-failed") return "ck.killResult.rollback-failed";
  if (result === "kill-failed") return "ck.killResult.kill-failed";
  return "ck.killResult.refused";
}

/**
 * I1: the gate's skip word → the sentence the operator reads. Every word the service can publish has its own
 * entry (cooling / capped / silenced / foreign-no-default-route are the ones the card must never collapse into
 * a generic "not offered"); an unknown word falls back to the "no foreign device" sentence.
 */
export function killSkipKey(reason: string): MessageKey {
  if (reason === "no-leak") return "ck.killSkip.no-leak";
  if (reason === "upstream-down") return "ck.killSkip.upstream-down";
  if (reason === "patching") return "ck.killSkip.patching";
  if (reason === "cooling") return "ck.killSkip.cooling";
  if (reason === "capped") return "ck.killSkip.capped";
  if (reason === "silenced") return "ck.killSkip.silenced";
  if (reason === "restored") return "ck.killSkip.restored";
  if (reason === "foreign-no-default-route") return "ck.killSkip.foreign-no-default-route";
  return "ck.killSkip.no-foreign-device";
}


// ---- K / M: takeover state and real-data freshness (pure; the view computes no verdict) ----

/** K1: one button, one source. `taken-over` (or `releasing`) offers release; everything else offers takeover. */
export function takeoverIntent(status: StatusSnapshot | null | undefined): "takeover" | "release" {
  const phase = status?.takeover?.phase ?? "standby";
  return phase === "taken-over" || phase === "releasing" ? "release" : "takeover";
}

/** K2: a click while entering or releasing is refused; no second request can race the state machine. */
export function takeoverBusy(status: StatusSnapshot | null | undefined): boolean {
  const phase = status?.takeover?.phase ?? "";
  return phase === "entering" || phase === "releasing";
}

/**
 * v6.1.2 — a service reason is written for a log first and a person second. Before it reaches a pill on
 * the overview card, drop what only a log needs: a Windows device-instance path (`SWD\WINTUN\{GUID}`), a
 * bare GUID, an evidence-code list (`foreign-holder,route-holds-default`). The service side stopped
 * emitting them in 6.1.2; this keeps an older service's status.json from stretching the card again.
 */
export function plainReasonText(reason: string): string {
  let text = reason ?? "";
  // An instance path followed by its separator: `SWD\WINTUN\{GUID} / ` or `… / 强杀申请待点头：…`
  text = text.replace(/\b[A-Za-z0-9_]+\\[A-Za-z0-9_\\]*\{[^}]*\}\s*[/／·]\s*/g, "");
  text = text.replace(/\b[A-Za-z0-9_]+\\[A-Za-z0-9_\\]*\{[^}]*\}/g, "");
  // A bare GUID in braces.
  text = text.replace(/\{?[0-9A-Fa-f]{8}-[0-9A-Fa-f]{4}-[0-9A-Fa-f]{4}-[0-9A-Fa-f]{4}-[0-9A-Fa-f]{12}\}?/g, "");
  // A comma-separated list of lower-case evidence codes (`foreign-holder,route-holds-default`).
  text = text.replace(/\s*[/／]\s*([a-z]+(?:-[a-z]+)+(?:\s*,\s*[a-z]+(?:-[a-z]+)+)+)/g, "");
  // Whatever the removals left behind: doubled separators, stray trailing " / ".
  text = text.replace(/\s*[/／]\s*[/／]\s*/g, " / ").replace(/\s*[/／]\s*$/, "").replace(/\s{2,}/g, " ");
  return text.trim();
}

/** K5: intent says takeover while reality is standby — the window names the reason verbatim. */
export function takeoverMismatchText(status: StatusSnapshot | null | undefined): string {
  const takeover = status?.takeover;
  if (!takeover || takeover.intent !== "takeover" || takeover.phase !== "standby") return "";
  const reason = plainReasonText(takeover.reason || "").replace(/[。；;]+$/, "");
  return `意图接管·实际待机：${reason || "原因未记录"}`;
}

/**
 * v6.0.3 — which line the full-width stage band says while a takeover or a release runs.
 *
 * Pure projection of the service's own `takeover.steps` / `phase` / `verify`; the view never invents an
 * order. Four steps, in the order the service actually walks them: clear what holds the route → start the
 * tunnel → verify the exit and DNS → done. A run that ended back in `standby` without a verify `ok` is a
 * failure, and the caller prints the service's own reason next to it.
 */
export function takeoverStageKey(
  status: StatusSnapshot | null | undefined,
  intent: "takeover" | "release",
): "kill" | "start" | "verify" | "done" | "failed" {
  const takeover = status?.takeover;
  const phase = takeover?.phase ?? "standby";
  if (intent === "release") return phase === "releasing" ? "start" : "done";
  if (phase === "taken-over") return "done";
  if (phase === "standby") {
    const verify = takeover?.verify ?? "";
    // An empty verify on a standby machine just means "nothing ran yet", not a failure.
    return verify !== "" && verify !== "ok" ? "failed" : "start";
  }
  const steps = (takeover?.steps ?? []).join(" ");
  if (/verify/i.test(steps)) return "verify";
  if (/spawn|heal|core|tun/i.test(steps)) return "start";
  return "kill";
}

/** M3: adapter + ifIndex, default-route ownership and a real verify `ok` must all agree. */
export function takeoverEvidenceOk(status: StatusSnapshot | null | undefined): boolean {
  const live = status?.live;
  if (!live || status?.takeover?.phase !== "taken-over") return false;
  return (
    live.adapterName.length > 0 &&
    live.adapterIfIndex > 0 &&
    live.defaultRouteOwner.endsWith("· our tunnel") &&
    live.verifyResult === "ok"
  );
}

/**
 * v6.1.4: only a landed takeover whose M3 chain disagrees is "evidence degraded". Entering/standby are
 * separate states and must not borrow this amber warning; they are already shown as standby/checking.
 */
export function takeoverEvidenceDegraded(status: StatusSnapshot | null | undefined): boolean {
  return status?.takeover?.phase === "taken-over" && !takeoverEvidenceOk(status);
}

// ---- v5.1: the 30 s confirmation window that follows a takeover landing ----
//
// The window is the one thing that makes a takeover reversible by the person who just took the machine
// over: a tunnel that lands and cannot be looked at is a tunnel that eats the network silently. The state
// is tiny and pure so every sentence below is testable with a fake clock instead of a real 30-second wait.

/** How long the banner waits for the user before it releases the takeover by itself. */
export const TAKEOVER_CONFIRM_SECONDS = 30;

export interface TakeoverConfirm {
  /** `Date.now()` at the moment `taken-over` was first observed. */
  since: number;
  /** The user pressed 保留接管 — the window is spent and nothing will release on its own. */
  kept: boolean;
}

export function beginConfirm(now: number): TakeoverConfirm {
  return { since: now, kept: false };
}

/**
 * True only on the poll where the phase **becomes** `taken-over`.
 *
 * An empty/absent previous phase is the first observation of a session: a machine that was already taken
 * over before the window opened must never start a countdown nobody asked for, so that case is `false`.
 */
export function takeoverJustLanded(
  previous: string | null | undefined,
  next: string | null | undefined,
): boolean {
  if (previous === null || previous === undefined || previous === "") return false;
  return (next ?? "") === "taken-over" && previous !== "taken-over";
}

/** Whole seconds left, never negative, never above the ceiling. */
export function confirmRemaining(window: TakeoverConfirm, now: number): number {
  const left = TAKEOVER_CONFIRM_SECONDS - Math.floor((now - window.since) / 1000);
  return left > 0 ? Math.min(TAKEOVER_CONFIRM_SECONDS, left) : 0;
}

export type ConfirmVerdict = "running" | "kept" | "expired" | "cancelled";

/**
 * What the banner should do on this tick:
 *
 * - `kept`: the user owns the takeover; no timer is left running;
 * - `cancelled`: the machine is no longer `taken-over` (a hand release, a tray Quit, or an enter that never
 *   verified) — the auto-release must not fire on top of a release that already happened;
 * - `expired`: thirty seconds passed with no confirmation. The caller fires **one** release and clears the
 *   window, so the same verdict cannot release twice.
 */
export function confirmVerdict(
  window: TakeoverConfirm,
  phase: string | null | undefined,
  now: number,
): ConfirmVerdict {
  if (window.kept) return "kept";
  if ((phase ?? "") !== "taken-over") return "cancelled";
  return confirmRemaining(window, now) === 0 ? "expired" : "running";
}

/**
 * v5.1: the short next step under a check-table row that is not `ok`.
 *
 * The table used to state a fault and stop there ("检测到另一张 TUN 在抢" and nothing else), which is a dead
 * end for anyone who does not already know which product owns the other tunnel. One sentence, one place to
 * go. `""` means the row needs no advice: an `ok` row, or a leak row that already carries its repair card.
 */
export function checkNextStep(id: string, state: string, t: Translate): string {
  if (state === "ok") return "";
  switch (id) {
    case "rival-tun":
      return t("ck.next.rival");
    case "service":
      return t("ck.next.service");
    case "controller":
      return t("ck.next.controller");
    case "core":
      return t("ck.next.core");
    case "tun":
      return t("ck.next.tun");
    case "agent-compat":
      return t("ck.next.compat");
    default:
      return "";
  }
}

/**
 * v5.1: the same courtesy inside the audit table. A `foreign-fake-ip` leak is named as what it is (another
 * tunnel's pool is resolving for us) because no Local-side switch can fix it; a plain `untested` row says
 * how to get a reading instead of leaving a blank.
 */
export function probeNextStep(
  id: ProbeId,
  verdict: Verdict | null,
  evidence: string,
  t: Translate,
): string {
  if (!verdict || verdict === "pass") return "";
  if (verdict === "leak") {
    if (evidence.includes("reason=foreign-fake-ip")) return t("ck.next.foreignFake");
    if (id === "p7") return t("ck.next.p7Leak");
    return "";
  }
  if (verdict === "untested") return isSentinelProbe(id) ? "" : t("ck.next.untested");
  return "";
}


/** Seconds since `HH:MM:SS` (or a full `YYYY-MM-DD HH:MM:SS` stamp) on the same machine clock. `NaN` when absent or unparsable. */
function secondsSinceStamp(stamp: string, now: Date): number {
  // The service writes `local_stamp()` = `YYYY-MM-DD HH:MM:SS`; older status files carry the bare clock time.
  // Only the clock part is compared, so a freshly written stamp is never read as unparsable ("数据过期").
  const clock = stamp.trim().includes(" ") ? stamp.trim().split(/\s+/).pop() ?? "" : stamp.trim();
  const match = /^(\d{2}):(\d{2}):(\d{2})$/.exec(clock);
  if (!match) return Number.NaN;
  const at = Number(match[1]) * 3600 + Number(match[2]) * 60 + Number(match[3]);
  const current = now.getHours() * 3600 + now.getMinutes() * 60 + now.getSeconds();
  let diff = current - at;
  if (diff < -43200) diff += 86400; // midnight wrap
  return diff;
}

export type LiveFreshness = "fresh" | "stale" | "unavailable";

/** M2: no reading, or older than 5 s, never poses as fresh controller data. */
export function liveFreshness(status: StatusSnapshot | null | undefined, now: Date = new Date()): LiveFreshness {
  const live = status?.live;
  if (!live || !live.ok || status?.takeover?.phase !== "taken-over" || !live.updatedAt) return "unavailable";
  const age = secondsSinceStamp(live.updatedAt, now);
  if (Number.isNaN(age) || age > 5) return "stale";
  return "fresh";
}

/** M4: split the 60 s sample list at real gaps — a missing beat stays blank, never interpolated. */
export function curveSegments(samples: LiveSample[], maxGapSeconds = 3): LiveSample[][] {
  const segments: LiveSample[][] = [];
  let current: LiveSample[] = [];
  let previous: number | null = null;
  for (const sample of samples) {
    const at = secondsOf(sample.time);
    const gap = previous === null || Number.isNaN(at) ? 0 : at - previous;
    if (current.length > 0 && (!Number.isFinite(gap) || gap <= 0 || gap > maxGapSeconds)) {
      segments.push(current);
      current = [];
    }
    current.push(sample);
    if (Number.isFinite(at)) previous = at;
  }
  if (current.length > 0) segments.push(current);
  return segments;
}

function secondsOf(stamp: string): number {
  // Same tolerance as `secondsSinceStamp`: a full stamp is plotted by its clock part, never dropped.
  const clock = stamp.trim().includes(" ") ? stamp.trim().split(/\s+/).pop() ?? "" : stamp.trim();
  const parts = clock.split(":").map(Number);
  if (parts.length !== 3 || parts.some((n) => !Number.isFinite(n))) return Number.NaN;
  return parts[0] * 3600 + parts[1] * 60 + parts[2];
}

/** K2 capsule: a taken-over capsule can only be gold when the M3 chain agrees; any mismatch degrades it. */
export function capsuleGold(status: StatusSnapshot | null | undefined): boolean {
  const base = statusZoneState(status).gold;
  if (!base) return false;
  if (status?.takeover?.phase === "taken-over") return takeoverEvidenceOk(status);
  return true;
}
