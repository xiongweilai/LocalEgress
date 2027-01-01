/**
 * The IPC boundary. Every shape here mirrors a `Serialize` struct in `crates/le-gui/src/dto.rs`,
 * `apply.rs` or `probe_cmd.rs`; there is no other channel between the view and the machine.
 *
 * The controller secret has no field here at all — not an empty one, no field — so no view can ever
 * print it, log it, or put it in a clipboard.
 */
import { invoke } from "@tauri-apps/api/core";

export interface StatusSnapshot {
  time: string;
  upstream: boolean;
  adapter: boolean;
  health: boolean;
  proxyEnable: number;
  proxyServer: string;
  mihomoPid: number;
  /** Core the service is actually running (`mihomo` | `clash-rs`); empty in an older snapshot. */
  coreKind: string;
  preset: string;
  service: string;
  lastError: string;
  activeUpstream: string;
  conflicts: string[];
  controller: boolean;
  hotspotCompat: boolean;
  hotspotAdapter: string;
  hotspotProxy: string;
  outboundInterface: string;
  leaseId: string;
  leasePhase: string;
  leaseOwner: string;
  recoveryBlocked: boolean;
  recoveryBlockedReason: string;
  recoveryRequestedAt: string;
  /** Upstream auto-follow state: `idle` | `following` | `followed` | `prompt` | `follow-failed`. */
  followState: string;
  /** `kind host:port` the follow most recently targeted, empty when none. */
  followTarget: string;
  /** Detail for the last follow attempt, empty when idle. */
  followMessage: string;
  /** The upstream audit — the single source of the check table and the capsule (2.3.0). */
  audit: AuditStatus;
  takeover: TakeoverStatus;
  live: LiveData;
}

export type Verdict = "pass" | "leak" | "untested";

export type ProbeId = "p1" | "p2" | "p3" | "p4" | "p5" | "p6" | "p7";

export interface ProbeResult {
  probe: ProbeId;
  verdict: Verdict;
  /** `k=v;k=v` readings, no spaces. */
  evidence: string;
  /** A short machine word (`inconsistent`, `no-local-ipv6`, `dead-loopback`, …), empty on a pass. */
  reason: string;
  millis: number;
  /** `upstream-socks5` | `upstream-http` | `direct` | `direct-udp` | `system` | `none` */
  path: string;
}

export type AuditTier = "passed" | "passed-with-untested" | "leak-found" | "upstream-down";

export interface AuditReport {
  id: number;
  trigger: string;
  startedAt: string;
  finishedAt: string;
  tier: AuditTier | null;
  probes: ProbeResult[];
  exitIp: string;
  exitCountry: string;
  exitSources: string;
  upstream: string;
  message: string;
}

/** I1 补位中心：2.3.2 j4.8 强杀状态，由服务层 status.json → audit.kill 发布，窗口只读与作答。 */
export interface KillCandidateDto {
  friendlyName: string;
  instanceId: string;
  /** `own` | `foreign` | `unknown`. */
  class: string;
  /** `name-not-ours`, `foreign-holder`, `route-holds-default`, `desc-other-product`, `own-core-running`, `stale-node`. */
  evidence: string;
  /** PnP status word (`OK`, `Unknown`, …). */
  status: string;
  /** Adapter ifIndex; 0 when the PnP node has no adapter. */
  ifIndex: number;
  stale: boolean;
  carriesDefault: boolean;
}

export interface KillOfferDto {
  /** `""` | `offered` | `skipped` | `executing` | `done`. */
  state: string;
  since: string;
  device: string;
  deviceName: string;
  deviceClass: string;
  evidence: string;
  trigger: string;
  triggerEvidence: string;
  carryV6: boolean;
  appliedThisHour: number;
  limitThisHour: number;
  result: string;
  resultNote: string;
  recheck: string;
  skipReason: string;
  restore: boolean;
  candidates: KillCandidateDto[];
}

/** K: the service-owned takeover state machine published in status.json. */
export interface TakeoverStatus {
  /** `standby` | `entering` | `taken-over` | `releasing`. */
  phase: string;
  /** Persisted intent: `takeover` | `release` | `""`. */
  intent: string;
  since: string;
  reason: string;
  steps: string[];
  elapsedMs: number;
  verify: string;
  verifyAt: string;
  timeoutMs: number;
  requestedBy: string;
  /** 6.1.0: `blocked` while the temporary public-IPv6 block is on, `off`, `skipped:…` or `failed:…`. */
  ipv6Guard?: string;
  /** 6.1.4: `blocked` while the private/link-local DNS bypass rule is on, `off` or `failed:…`. */
  dnsGuard?: string;
}

/** M: one real 1 s controller sample; gaps are omitted, never interpolated. */
export interface LiveSample {
  time: string;
  up: number;
  down: number;
}

export interface LiveConnection {
  process: string;
  destination: string;
  rule: string;
  outbound: string;
}

/** M: real controller data only. `None` means "no reading", never zero and never an estimate. */
export interface LiveData {
  source: string;
  updatedAt: string;
  ok: boolean;
  error: string;
  upBps: number | null;
  downBps: number | null;
  active: number | null;
  rows: LiveConnection[];
  exitIp: string;
  exitCountry: string;
  adapterName: string;
  adapterIfIndex: number;
  defaultRouteOwner: string;
  verifyResult: string;
  verifyAt: string;
  samples: LiveSample[];
}

export interface AuditStatus {
  /** `checking` | `passed` | `leak-found` | `patching` | `upstream-down`; empty when the audit is off. */
  state: string;
  /** `waiting-upstream` | `probing` | `idle`. */
  phase: string;
  since: string;
  waitingSeconds: number;
  expired: boolean;
  patchItem: string;
  patchNote: string;
  message: string;
  last: AuditReport | null;
  /** T3.2: leaks seen before with the same fingerprint, persisted across restarts (`data/known-leaks.json`). */
  knownLeaks: KnownLeak[];
  /** j4.8: the strong-kill offer, its gates and its outcome; published by the service in status.json. */
  kill?: KillOfferDto | null;
}

/** T3.2: one leak already recorded, so a daily repeat is not dressed up as a new finding. */
export interface KnownLeak {
  probe: string;
  /** `<probe>|<reason>|<evidence>`: the same token the probe row carries. */
  fingerprint: string;
  /** The evidence as first seen; the window matches its rows on this because it is the text they display. */
  evidence: string;
  /** Local stamp of the first report that carried it. */
  firstSeen: string;
}

export interface SnapshotDto {
  root: string;
  version: string | null;
  status: StatusSnapshot;
  statusPresent: boolean;
  statusError: string;
  /** v6.1.3: live SCM answer; authoritative over the old `status.service` word. */
  serviceRunning: boolean;
  /** v6.1.3: age of status.json in seconds; null when the file or its mtime is unavailable. */
  statusAgeSec: number | null;
}

export interface VersionDto {
  root: string;
  version: string | null;
}

export interface ListenerDto {
  address: string;
  port: number;
  pid: number;
  process: string;
  pinned: boolean;
  wildcard: boolean;
}

export interface AdapterDto {
  name: string;
  description: string;
  ifIndex: number;
  isUp: boolean;
  isWireless: boolean;
  ipv4: string;
  prefixLen: number;
  gateway: string;
  isHotspot: boolean;
  isDefault: boolean;
  /** `tun` | `loopback` | `hotspot` | `wireless` | `ethernet` | `down` */
  kind: string;
}

export interface RouteDto {
  interfaceIndex: number;
  gateway: string;
  prefixLen: number;
  adapter: string;
}

export interface AdaptersDto {
  adapters: AdapterDto[];
  defaultRoute: RouteDto | null;
  hotspot: string;
}

export interface ConfigDto {
  present: boolean;
  error: string;
  upstreamKind: string;
  upstreamHost: string;
  upstreamPort: number;
  upstreamUdp: boolean;
  fallbacks: string[];
  autoDetect: boolean;
  /** Service-side port migration; distinct from `autoDetect`, on by default. */
  autoFollow: boolean;
  tunEnabled: boolean;
  tunAdapter: string;
  tunStack: string;
  tunMtu: number;
  ipv6: boolean;
  disableIpv6OnTun: boolean;
  dnsMode: string;
  /** Agent compatibility: keep the listed AI/agent domains out of fake-ip. */
  agentCompat: boolean;
  agentCompatDomains: string[];
  rulesPreset: string;
  proxyMode: string;
  findProcess: boolean;
  hotspotCompat: boolean;
  hotspotProxyPort: number;
  /** GUI watchdog: close a leftover loopback system proxy while the service is Running. */
  autoClearResidualProxy: boolean;
  logRotateMb: number;
  logKeep: number;
  controllerEnabled: boolean;
  controllerPort: number;
  /** Selected core (`mihomo` | `clash-rs`). H1: absent means `clash-rs`. */
  coreKind: string;
  autoPatch: boolean;
  auditEnabled: boolean;
  auditMaxAgeS: number;
  auditDebounceS: number;
}

/** H2 核心管理: service-collected fingerprint facts; the GUI only displays them. */
export interface CoreInfoDto {
  coreKind: string;
  version: string;
  controllerOk: boolean;
  tunEnable: boolean;
  tunAdapter: string;
  adapterPresent: boolean;
  expectedProcess: string;
  processName: string;
  processRunning: boolean;
  fakeIpPool: string;
  configGenerated: boolean;
}

export type CheckState = "ok" | "warn" | "bad" | "unknown";

export interface CheckDto {
  id: string;
  label: string;
  state: CheckState;
  detail: string;
}

export interface DiagDto {
  path: string;
  files: number;
  absent: number;
  secrets: number;
  ips: number;
  maskedPaths: number;
  dryRun: boolean;
}

export interface LogTailDto {
  name: string;
  lines: string[];
  totalLines: number;
  error: string;
}

export interface RecoveryDto {
  requestedAt: string;
  path: string;
}

// ---------------------------------------------------------------------------
// live traffic
// ---------------------------------------------------------------------------

export interface ConnectionRowDto {
  process: string;
  destination: string;
  rule: string;
  outbound: string;
  download: number;
  upload: number;
}

export interface ProcessSummaryDto {
  process: string;
  download: number;
  upload: number;
  count: number;
  proxiedPct: number;
}

export interface ConnectionsDto {
  checkedAt: string;
  downloadTotal: number;
  uploadTotal: number;
  active: number;
  processes: ProcessSummaryDto[];
  rows: ConnectionRowDto[];
}

// ---------------------------------------------------------------------------
// probes
// ---------------------------------------------------------------------------

export interface ProbeDto {
  proxyIp: string;
  proxyCountry: string;
  directIp: string;
  /** Why the proxied side has no address: a timeout, an unreachable controller, a negative-cache hit. */
  proxyError: string;
  /** Why the direct side has no address, in the same terms. */
  directError: string;
  /** `ok` | `partial` | `failed` */
  state: string;
  detail: string;
  checkedAt: string;
  cached: boolean;
}

export interface LocalProxyDto {
  port: number;
  address: string;
  process: string;
  pid: number;
  /** `proxy` when the image looks like a proxy, `port` when only the port is interesting. */
  kind: string;
  loopback: boolean;
  /** `socks5` | `http` once a handshake answered; empty when none did. */
  proto: string;
  /** Round-trip of that handshake in milliseconds; 0 when nothing answered. */
  latencyMs: number;
  /** True only for a real SOCKS5 greeting or HTTP CONNECT reply — an open port alone is not a proxy. */
  ok: boolean;
}

/** One remembered upstream. There is no credential field here, by design. */
export interface UpstreamHistoryEntry {
  /** `socks5` | `http` */
  kind: string;
  host: string;
  port: number;
  /** A display name (`xray.exe`), empty when nothing named it. */
  label: string;
  lastUsedAt: string;
}

export interface UpstreamHistoryDto {
  path: string;
  /** Newest first, at most 10, deduplicated by `kind + host + port`. */
  entries: UpstreamHistoryEntry[];
  /** Non-empty when the file exists but could not be read. */
  error: string;
}

export interface EndpointTestDto {
  ok: boolean;
  millis: number;
  detail: string;
}

// ---------------------------------------------------------------------------
// writes
// ---------------------------------------------------------------------------

export interface WriteReportDto {
  configPath: string;
  changed: string[];
  verified: string[];
  /** `verified` | `unchanged` | `pending` */
  liveState: string;
  liveDetail: string;
  pending: string[];
  checkedAt: string;
}

export interface ReloadReportDto {
  configPath: string;
  verified: string[];
  summary: string;
  checkedAt: string;
}

export interface UpstreamEditDto {
  kind: string;
  host: string;
  port: number;
  fallbacks: string[];
  autoDetect: boolean;
  autoFollow: boolean;
}

export interface SettingsEditDto {
  preset: string;
  proxyMode: string;
  ipv6: boolean;
  disableIpv6OnTun: boolean;
  hotspotCompat: boolean;
  hotspotProxyPort: number;
  autoClearResidualProxy: boolean;
  logRotateMb: number;
  logKeep: number;
  agentCompat: boolean;
  agentCompatDomains: string[];
  autoPatch?: boolean;
  auditEnabled?: boolean;
  auditMaxAgeS?: number;
  auditDebounceS?: number;
}

// ---------------------------------------------------------------------------
// custom rules
// ---------------------------------------------------------------------------

export interface RuleDto {
  /** `domain` | `domain-suffix` | `process` | `ip-cidr` — or a legacy spelling kept verbatim. */
  kind: string;
  value: string;
  /** `PROXY` | `DIRECT` | `REJECT` — the only three mihomo accepts. */
  action: string;
  note: string;
  /** False for a stored rule the shipped renderer would skip: shown, kept, never silently dropped. */
  supported: boolean;
  yaml: string;
}

export interface RulesDto {
  configPath: string;
  present: boolean;
  preset: string;
  rules: RuleDto[];
  preview: string;
  error: string;
  types: string[];
  maxRules: number;
}

// ---------------------------------------------------------------------------
// the 24 h quality window
// ---------------------------------------------------------------------------

export interface QualityPointDto {
  epoch: number;
  latencyMs: number;
  /** `ok` | `degraded` | `down` */
  state: string;
  active: number;
}

export interface QualityEventDto {
  start: string;
  seconds: number;
  reason: string;
}

export interface QualityDto {
  checkedAt: string;
  since: string;
  samples: number;
  sampleSeconds: number;
  windowSeconds: number;
  onlinePct: number;
  avgLatencyMs: number;
  interruptions: number;
  proxyPct: number;
  /** 24 slots, oldest → newest: `none` | `ok` | `degraded` | `down`. */
  bar: string[];
  points: QualityPointDto[];
  events: QualityEventDto[];
  degradedMs: number;
  metricsDir: string;
  files: number;
  maxFiles: number;
  note: string;
}

// ---------------------------------------------------------------------------
// calls
// ---------------------------------------------------------------------------

export const readSnapshot = () => invoke<SnapshotDto>("read_snapshot");
export const readVersion = () => invoke<VersionDto>("read_version");
export const listListeners = () => invoke<ListenerDto[]>("list_listeners");
export const listAdapters = () => invoke<AdaptersDto>("list_adapters");
export const readConfig = () => invoke<ConfigDto>("read_config");
export const readCoreInfo = () => invoke<CoreInfoDto>("read_core_info");
export const readChecks = () => invoke<CheckDto[]>("read_checks");
export const readConnections = () => invoke<ConnectionsDto>("read_connections");

export const readLogTail = (name: string, lines?: number) =>
  invoke<LogTailDto>("read_log_tail", { name, lines: lines ?? null });

export const exportDiag = (out: string | null, logs: number | null, dryRun: boolean) =>
  invoke<DiagDto>("export_diag", { out, logs, dryRun });

export const requestRecovery = () => invoke<RecoveryDto>("request_recovery");
/** "Check now": drops `data\audit-request.json`; the service answers on its next heartbeat. */
export const requestAudit = () => invoke<RecoveryDto>("request_audit");
/** A consented patch (`j4.1` … `j4.4`). For `j4.3` the window clears the residue before asking. */
export const requestPatch = (item: string) => invoke<RecoveryDto>("request_patch", { item });
/**
 * I1: the operator's answer to a strong-kill offer — `approved` (remove the offered device), `rejected` (not
 * this device for this leak again in this session), `restore` (undo the last kill) or `reoffer` (clear this
 * leak's refusals for the session and let the same gate decide again). The window never removes a device itself.
 */
/** K: active takeover or release intent; the service owns heal, spawn, verify, rollback and re-check. */
export const requestTakeover = (intent: "takeover" | "release") =>
  invoke<RecoveryDto>("request_takeover", { intent });
export const requestKill = (
  decision: "approved" | "rejected" | "restore" | "reoffer",
  device: string,
  deviceName: string,
) => invoke<RecoveryDto>("request_kill", { decision, device, deviceName });
/** Service-side core switch; the service verifies and rolls back on failure. */
export const requestCoreSwitch = (target: string) =>
  invoke<RecoveryDto>("request_core_switch", { target });
export const openRoot = () => invoke<void>("open_root");
export const copyText = (text: string) => invoke<void>("copy_text", { text });
export const hideWindow = () => invoke<void>("hide_window");
export const quitApp = () => invoke<void>("quit_app");
/**
 * Reported the moment `app-exiting` arrives, so `data/logs/gui-exit.log` carries the webview side of the exit
 * timeline next to the GUI's own lines. The returned stamp is the one written to the log.
 */
export const noteExitVisible = () => invoke<string>("note_exit_visible");

export const probeExitIps = (force: boolean) => invoke<ProbeDto>("probe_exit_ips", { force });
export const cachedExitIps = () => invoke<ProbeDto | null>("cached_exit_ips");
export const detectLocalProxies = () => invoke<LocalProxyDto[]>("detect_local_proxies");
export const testUpstream = (proto: string, host: string, port: number) =>
  invoke<EndpointTestDto>("test_upstream", { proto, host, port });

export const saveUpstream = (edit: UpstreamEditDto) =>
  invoke<WriteReportDto>("save_upstream", { edit });

/**
 * Switch the live upstream to one endpoint and wait for the verified reload.
 *
 * The resolve is the proof: the command only returns after `PUT /configs?force=true` **and** the `GET /configs`
 * read-back agreed. A rejected promise is the real error text from Rust.
 */
export const switchUpstream = (kind: string, host: string, port: number, label: string) =>
  invoke<WriteReportDto>("switch_upstream", { kind, host, port, label });

export const readUpstreamHistory = () => invoke<UpstreamHistoryDto>("read_upstream_history");
export const removeUpstreamHistory = (kind: string, host: string, port: number) =>
  invoke<UpstreamHistoryDto>("remove_upstream_history", { kind, host, port });
export const saveSettings = (edit: SettingsEditDto) =>
  invoke<WriteReportDto>("save_settings", { edit });
export const setPreset = (preset: string) => invoke<WriteReportDto>("set_preset", { preset });
export const setPaused = (paused: boolean) => invoke<WriteReportDto>("set_paused", { paused });
export const reloadConfigs = () => invoke<ReloadReportDto>("reload_configs");
/** `start_service` answers `running` (proved by polling the SCM) or `elevation-requested` (the UAC prompt is
 * in front of the user and only they can accept it). A service that never reaches Running is an error. */
export const startService = () => invoke<string>("start_service");
export const flushDnsCache = () => invoke<void>("flush_dns_cache");

export const readRules = () => invoke<RulesDto>("read_rules");
export const previewRules = (rules: RuleDto[], preset: string) =>
  invoke<string>("preview_rules", { rules, preset });
export const saveRules = (rules: RuleDto[]) => invoke<WriteReportDto>("save_rules", { rules });

/**
 * One process, one action. `RESET` deletes the custom rule instead of writing one.
 *
 * The argument is an image name (`chrome.exe`), never a path; the backend takes the basename anyway and
 * refuses the three images that carry the tunnel.
 */
export type ProcessRuleAction = "PROXY" | "DIRECT" | "REJECT" | "RESET";

export const setProcessRule = (processName: string, action: ProcessRuleAction) =>
  invoke<WriteReportDto>("set_process_rule", { processName, action });

/** The admin logon task as the scheduler reports it — there is no cached copy on this side either. */
export const getAdminAutostart = () => invoke<boolean>("get_admin_autostart");
export const setAdminAutostart = (enabled: boolean) =>
  invoke<boolean>("set_admin_autostart", { enabled });

export const readQuality = () => invoke<QualityDto>("read_quality");

/** Result of the bounded DNS lookup behind the agent-compat "verify resolution" button. */
export interface ResolveDto {
  /** Bare hostname actually looked up. */
  domain: string;
  /** Resolved IP addresses; empty when the lookup failed. */
  ips: string[];
  /** Reason the lookup did not answer; empty on success. */
  error: string;
}

export const resolveDomain = (domain: string) => invoke<ResolveDto>("resolve_domain", { domain });

/** A Tauri command failure arrives as a plain string. Keep it printable, never swallow it. */
export function errorText(error: unknown): string {
  if (typeof error === "string") return error;
  if (error instanceof Error) return error.message;
  return String(error);
}
