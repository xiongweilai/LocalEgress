import { test } from "node:test";
import { repairCardFor } from "./repair.ts";
import assert from "node:assert/strict";
import { existsSync, readFileSync } from "node:fs";
import {
  auditGold,
  auditRows,
  auditSentence,
  auditTierText,
  compatTestDomain,
  compatDomainList,
  parseCompatDomains,
  filterCustomCompatDomains,
  normalizeCompatDomain,
  BUILTIN_AGENT_COMPAT_DOMAINS,
  egressPath,
  isFakeIpv4,
  probeProgress,
  serviceIsRunning,
  sentinelUntested,
  shouldSeedDraft,
  tunStartFailed,
  tunnelNotServing,
  TUN_START_FAILED,
  headline,
  recoveryOutcome,
  verdictTone,
  auditStandby,
  statusZoneState,
  standbyTone,
  beginConfirm,
  checkNextStep,
  confirmRemaining,
  confirmVerdict,
  probeNextStep,
  takeoverJustLanded,
  TAKEOVER_CONFIRM_SECONDS,
  standbyPatch,
  standbyPatchCannotCarryV6,
  knownLeakOf,
  webrtcLeakSentence,
  killResultKey,
  killSkipKey,
  capsuleGold,
  curveSegments,
  liveFreshness,
  takeoverEvidenceDegraded,
  takeoverEvidenceOk,
  takeoverIntent,
  plainReasonText,
  takeoverMismatchText,
  takeoverStageKey,
  guardCoveredLeak,
  guardCoversLeaks,
  publicV6Guarded,
  serviceStoppedHeadline,
  snapshotClock,
  snapshotDriveSignature,
  TAKEOVER_DRIVE_MAX_MS,
  TAKEOVER_DRIVE_UNCHANGED_MS,
  takeoverDriveExit,
  takeoverServiceGate,
  titleOrbTone,
} from "./derive.ts";
import type { AuditReport, ConfigDto, ProbeResult, SnapshotDto, StatusSnapshot } from "./ipc";
import type { Translate } from "./i18n";

function snapshot(over: Partial<StatusSnapshot>): StatusSnapshot {
  return {
    time: "",
    upstream: false,
    adapter: false,
    health: false,
    proxyEnable: 0,
    proxyServer: "",
    mihomoPid: 0,
    preset: "",
    service: "running",
    lastError: "",
    activeUpstream: "",
    conflicts: [],
    controller: false,
    hotspotCompat: false,
    hotspotAdapter: "",
    hotspotProxy: "",
    outboundInterface: "",
    leaseId: "",
    leasePhase: "",
    leaseOwner: "",
    recoveryBlocked: false,
    recoveryBlockedReason: "",
    recoveryRequestedAt: "",
    followState: "",
    followTarget: "",
    followMessage: "",
    audit: {
      state: "",
      phase: "",
      since: "",
      waitingSeconds: 0,
      expired: false,
      patchItem: "",
      patchNote: "",
      message: "",
      last: null,
      knownLeaks: [],
    },
    ...over,
  };
}

const noConfig: ConfigDto | null = null;

const configuredUpstream: ConfigDto = {
  present: true,
  error: "",
  upstreamKind: "socks5",
  upstreamHost: "127.0.0.1",
  upstreamPort: 11808,
  upstreamUdp: false,
  fallbacks: [],
  autoDetect: false,
  autoFollow: true,
  tunEnabled: true,
  tunAdapter: "",
  tunStack: "",
  tunMtu: 0,
  ipv6: false,
  disableIpv6OnTun: false,
  dnsMode: "",
  agentCompat: false,
  agentCompatDomains: [],
  rulesPreset: "global",
  proxyMode: "",
  findProcess: false,
  hotspotCompat: false,
  hotspotProxyPort: 8899,
  autoClearResidualProxy: true,
  logRotateMb: 1,
  logKeep: 1,
  controllerEnabled: false,
  controllerPort: 0,
};

test("direct preset reads direct even when the upstream answers", () => {
  assert.equal(egressPath(snapshot({ upstream: true }), noConfig, "direct", false), "direct");
});

test("cn-direct reads upstream when the proxy answers", () => {
  assert.equal(egressPath(snapshot({ upstream: true }), noConfig, "cn-direct", false), "upstream");
});

test("global reads upstream when the proxy answers", () => {
  assert.equal(egressPath(snapshot({ upstream: true }), noConfig, "global", false), "upstream");
});

test("paused reads direct regardless of preset", () => {
  assert.equal(egressPath(snapshot({ upstream: true }), noConfig, "cn-direct", true), "direct");
  assert.equal(egressPath(snapshot({ upstream: true }), noConfig, "global", true), "direct");
});

test("direct preset ignores a healthy named tunnel", () => {
  const s = snapshot({ health: true, adapter: true, activeUpstream: "socks5 127.0.0.1:11808" });
  assert.equal(egressPath(s, configuredUpstream, "direct", false), "direct");
});

test("proxy preset with no live endpoint reads direct", () => {
  assert.equal(egressPath(snapshot({}), noConfig, "cn-direct", false), "direct");
  assert.equal(egressPath(snapshot({}), noConfig, "global", false), "direct");
});

test("proxy preset keeps upstream on a healthy named tunnel the socket probe missed", () => {
  const s = snapshot({ health: true, adapter: true, activeUpstream: "socks5 127.0.0.1:11808" });
  assert.equal(egressPath(s, configuredUpstream, "global", false), "upstream");
});

test("a stopped service reads direct even with a live proxy preset and answering endpoint", () => {
  for (const service of ["stopped", "recovery-required", "RELEASING", ""]) {
    const s = snapshot({ service, upstream: true });
    assert.equal(egressPath(s, noConfig, "global", false), "direct", `service=${service}`);
  }
});

test("serviceIsRunning accepts only the running word", () => {
  assert.ok(serviceIsRunning("running"));
  assert.ok(!serviceIsRunning("Stopped"));
  assert.ok(!serviceIsRunning(""));
  assert.ok(!serviceIsRunning("recovery-required"));
});

test("isFakeIpv4 matches the 198.18.0.0/15 fake-ip pool only", () => {
  for (const ip of ["198.18.0.1", "198.18.255.255", "198.19.0.1", "198.19.255.255"]) {
    assert.ok(isFakeIpv4(ip), ip);
  }
  for (const ip of ["198.17.255.255", "198.20.0.1", "127.0.0.1", "1.2.3.4", "10.0.0.1", "", "not-an-ip"]) {
    assert.ok(!isFakeIpv4(ip), ip);
  }
});

test("compatTestDomain strips wildcards, scheme and port and falls back to claude.ai", () => {
  assert.equal(compatTestDomain(["+.claude.ai"]), "claude.ai");
  assert.equal(compatTestDomain(["*.anthropic.com", "+.openai.com"]), "anthropic.com");
  assert.equal(compatTestDomain(["https://chatgpt.com/", "localhost:8080"]), "chatgpt.com");
  assert.equal(compatTestDomain(["  ", ""]), "claude.ai");
  assert.equal(compatTestDomain(undefined), "claude.ai");
});

test("normalizeCompatDomain strips scheme, path, port and wildcard prefix", () => {
  assert.equal(normalizeCompatDomain("claude.ai"), "+.claude.ai");
  assert.equal(normalizeCompatDomain("*.anthropic.com"), "+.anthropic.com");
  assert.equal(normalizeCompatDomain("https://openai.com/path?q=1"), "+.openai.com");
  assert.equal(normalizeCompatDomain("chatgpt.com:8443"), "+.chatgpt.com");
  assert.equal(normalizeCompatDomain("user@grok.com"), "+.grok.com");
  assert.equal(normalizeCompatDomain("localhost"), null);
  assert.equal(normalizeCompatDomain("not a domain"), null);
  assert.equal(normalizeCompatDomain(""), null);
});

test("parseCompatDomains splits on newline, comma, semicolon and space, de-duplicates", () => {
  const parsed = parseCompatDomains(
    "claude.ai, *.anthropic.com; openai.com\n  chatgpt.com claude.ai  ",
  );
  assert.deepEqual(parsed, ["+.claude.ai", "+.anthropic.com", "+.openai.com", "+.chatgpt.com"]);
  assert.equal(parseCompatDomains("").length, 0);
});

test("compatDomainList keeps built-ins and appends custom without dropping built-ins", () => {
  const list = compatDomainList(["+.claude.ai", "extra-agent.example.com"]);
  // The duplicate built-in counts once; every built-in survives; the custom extra is appended.
  assert.equal(list.filter((d) => d === "+.claude.ai").length, 1);
  for (const builtin of BUILTIN_AGENT_COMPAT_DOMAINS) {
    assert.ok(list.includes(builtin), `missing built-in ${builtin}`);
  }
  assert.ok(list.includes("+.extra-agent.example.com"));
  assert.equal(compatDomainList(undefined).length, BUILTIN_AGENT_COMPAT_DOMAINS.length);
});

test("filterCustomCompatDomains strips built-ins and keeps the custom extras de-duplicated", () => {
  // Legacy installs echoed the old short built-in list back into the custom field; those must drop out.
  const out = filterCustomCompatDomains([
    "+.claude.ai",
    "https://anthropic.com",
    "*.openai.com",
    "chatgpt.com",
    "+.deepseek.com",
    "+.deepseek.com",
  ]);
  assert.deepEqual(out, ["+.deepseek.com"]);
  assert.deepEqual(filterCustomCompatDomains(undefined), []);
  assert.deepEqual(filterCustomCompatDomains([]), []);
});

test("tunStartFailed reads only the supervisor's own state word", () => {
  assert.ok(tunStartFailed(snapshot({ service: TUN_START_FAILED, adapter: false })));
  assert.ok(tunStartFailed(snapshot({ service: " TUN-START-FAILED " })));
  assert.ok(!tunStartFailed(snapshot({ service: "running" })));
  assert.ok(!tunStartFailed(snapshot({ service: "recovery-required" })));
});

test("tunnelNotServing names a provably dead tunnel, never hotspot or a healthy run", () => {
  // The false-green case: core answers, adapter absent, state word says nothing came up.
  assert.ok(tunnelNotServing(snapshot({ service: TUN_START_FAILED, adapter: false })));
  // Running but the adapter dropped: traffic cannot enter either.
  assert.ok(tunnelNotServing(snapshot({ service: "running", adapter: false })));
  // Healthy run: adapter up.
  assert.ok(!tunnelNotServing(snapshot({ service: "running", adapter: true })));
  // Hotspot compatibility turns the TUN off by design; that is not a fault.
  assert.ok(!tunnelNotServing(snapshot({ service: "running", adapter: false, hotspotCompat: true })));
  // Stopped service is a different problem, already named by its own wording.
  assert.ok(!tunnelNotServing(snapshot({ service: "stopped", adapter: false })));
});

test("headline names the failed TUN ahead of an ACTIVE lease", () => {
  // The lease can still be ACTIVE after a failed restart. The headline must not read "carrying traffic".
  const t = ((key: string) => key) as unknown as Translate;
  const out = headline(
    {
      present: true,
      status: snapshot({
        service: TUN_START_FAILED,
        adapter: false,
        health: false,
        leasePhase: "ACTIVE",
        recoveryBlocked: true,
        recoveryBlockedReason: "tun-start-failed: could not create the TUN adapter",
      }),
    },
    t,
  );
  assert.equal(out.tone, "bad");
  assert.equal(out.text, "head.tunStartFailed");
});

test("headline refuses the golden pill when the tunnel is not serving", () => {
  // The field screenshot: `running` service, ACTIVE lease, adapter down, 0 connections, exit IP unreachable
  // — and the pill still said "carrying traffic · upstream".
  const t = ((key: string) => key) as unknown as Translate;
  const out = headline(
    {
      present: true,
      status: snapshot({
        service: "running",
        adapter: false,
        health: false,
        leasePhase: "ACTIVE",
        upstream: true,
        hotspotCompat: false,
      }),
    },
    t,
    "upstream",
  );
  assert.equal(out.tone, "warn");
  assert.equal(out.text, "head.tunNotServing");
});

test("headline refuses the golden pill when health is false even with the adapter up", () => {
  // An adapter that exists is not the same claim as "traffic is flowing": the service's own health verdict
  // gates the green pill.
  const t = ((key: string) => key) as unknown as Translate;
  const out = headline(
    {
      present: true,
      status: snapshot({
        service: "running",
        adapter: true,
        health: false,
        leasePhase: "ACTIVE",
        upstream: true,
      }),
    },
    t,
    "upstream",
  );
  assert.equal(out.tone, "warn");
  assert.equal(out.text, "head.notHealthy");
});

test("headline still carries traffic when the service is healthy", () => {
  const t = ((key: string) => key) as unknown as Translate;
  const out = headline(
    {
      present: true,
      status: snapshot({
        service: "running",
        adapter: true,
        health: true,
        leasePhase: "ACTIVE",
        upstream: true,
      }),
    },
    t,
    "upstream",
  );
  assert.equal(out.tone, "ok");
  assert.equal(out.text, "head.carrying");
});

test("a submitted recovery reports what it produced, never the mere submission", () => {
  const t = ((key: string) => key) as unknown as Translate;
  // A healthy service is the only success reading; `submitted` alone must never be sold as one.
  assert.equal(recoveryOutcome(snapshot({ health: true }), t), "app.recoveryOk");
  // The service refused before spawning: the reason it wrote is the sentence, not a generic "submitted".
  assert.equal(
    recoveryOutcome(
      snapshot({ health: false, recoveryBlocked: true, recoveryBlockedReason: "another program holds it" }),
      t,
    ),
    "app.recoveryBlocked",
  );
  // Nothing changed yet - and an empty state still says so instead of pretending.
  assert.equal(recoveryOutcome(snapshot({ health: false, service: "tun-start-failed" }), t), "app.recoveryPending");
  assert.equal(recoveryOutcome(snapshot({ health: false, service: "" }), t), "app.recoveryPending");
});

test("shouldSeedDraft keeps the local draft while unsaved edits are dirty", () => {
  // A polled snapshot must not clobber an in-progress edit: dirty draft blocks the seed.
  assert.ok(!shouldSeedDraft(configuredUpstream, true));
  // First load / after discard / after save: a present config may re-seed.
  assert.ok(shouldSeedDraft(configuredUpstream, false));
  // No snapshot yet: never seed.
  assert.ok(!shouldSeedDraft(noConfig, false));
  assert.ok(!shouldSeedDraft(noConfig, true));
});

// ---------------------------------------------------------------------------
// the thunder check — sentences and the gold claim
// ---------------------------------------------------------------------------

/** Keeps the `{n}` number in the returned text so a count can be asserted. */
const counting = ((key: string, vars?: Record<string, string | number>) =>
  vars && typeof vars.n === "number" ? `${key}#${vars.n}` : key) as unknown as Translate;

function probe(id: ProbeResult["probe"], verdict: ProbeResult["verdict"], over: Partial<ProbeResult> = {}): ProbeResult {
  return { probe: id, verdict, evidence: "", reason: "", millis: 12, path: "upstream-socks5", ...over };
}

function report(over: Partial<AuditReport> = {}): AuditReport {
  return {
    id: 1,
    trigger: "service-start",
    startedAt: "2026-12-29T10:00:00Z",
    finishedAt: "2026-12-29T10:00:05Z",
    tier: "passed",
    probes: [
      probe("p1", "pass", { evidence: "a=1.2.3.4;b=1.2.3.4" }),
      probe("p2", "pass"),
      probe("p3", "pass"),
      probe("p4", "pass"),
      probe("p5", "pass"),
      probe("p6", "pass"),
      probe("p7", "pass"),
    ],
    exitIp: "1.2.3.4",
    exitCountry: "US",
    exitSources: "ip-api:1.2.3.4/US;ipify:1.2.3.4",
    upstream: "socks5",
    message: "",
    ...over,
  };
}

function withAudit(over: Partial<StatusSnapshot["audit"]>): StatusSnapshot {
  return snapshot({
    audit: {
      state: "passed",
      phase: "",
      since: "",
      waitingSeconds: 0,
      expired: false,
      patchItem: "",
      patchNote: "",
      message: "",
      last: report(),
      knownLeaks: [],
      ...over,
    },
  });
}

test("a seven-probe pass is the only gold claim", () => {
  const status = withAudit({});
  assert.ok(auditGold(status));
  assert.deepEqual(auditSentence(status, counting), { tone: "ok", text: "head.auditPassed" });
  // One non-sentinel untested probe is a pass, but not a gold one: the view must not borrow the stronger claim.
  const partial = withAudit({
    last: report({ tier: "passed-with-untested", probes: [probe("p1", "pass"), probe("p4", "untested")] }),
  });
  assert.ok(!auditGold(partial));
  assert.deepEqual(auditSentence(partial, counting), { tone: "warn", text: "head.auditPartial#1" });
  // The sentinel's untested reading is expected on a clean machine (R1) and is not counted against the pass.
  const sentinelOnly = withAudit({
    last: report({ tier: "passed-with-untested", probes: [probe("p1", "pass"), probe("p3", "untested")] }),
  });
  assert.deepEqual(auditSentence(sentinelOnly, counting), { tone: "warn", text: "head.auditPartial#0" });
  // An expired pass stops being gold and says why.
  const stale = withAudit({ expired: true });
  assert.ok(!auditGold(stale));
  assert.deepEqual(auditSentence(stale, counting), { tone: "warn", text: "head.auditStale" });
});

test("the leak sentence counts leaks, not untested rows", () => {
  const status = withAudit({
    state: "leak-found",
    last: report({
      tier: "leak-found",
      probes: [probe("p1", "leak"), probe("p2", "leak"), probe("p3", "untested"), probe("p6", "pass")],
    }),
  });
  assert.ok(!auditGold(status));
  assert.deepEqual(auditSentence(status, counting), { tone: "bad", text: "head.auditLeaks#2" });
});

test("checking distinguishes the wait from the probes", () => {
  const waiting = withAudit({ state: "checking", phase: "waiting-upstream", waitingSeconds: 30, last: null });
  assert.deepEqual(auditSentence(waiting, counting), { tone: "idle", text: "head.auditWaiting#30" });
  const probing = withAudit({ state: "checking", phase: "probing", message: "probe 4/7 p5" });
  assert.equal(probeProgress("probe 4/7 p5"), 4);
  assert.equal(probeProgress(""), 0);
  assert.deepEqual(auditSentence(probing, counting), { tone: "idle", text: "head.auditProbing#4" });
});

test("an audit that is off leaves the old headline alone", () => {
  const status = withAudit({ state: "", last: null });
  assert.ok(!auditGold(status));
  assert.equal(auditSentence(status, counting), null);
  // An older service writes no audit block at all.
  assert.equal(auditSentence(snapshot({ audit: undefined as unknown as StatusSnapshot["audit"] }), counting), null);
});

test("the table always has seven rows in probe order, missing ones blank", () => {
  const rows = auditRows(report({ probes: [probe("p7", "pass"), probe("p1", "leak", { reason: "inconsistent" })] }));
  assert.equal(rows.length, 7);
  assert.deepEqual(rows.map((row) => row.id), ["p1", "p2", "p3", "p4", "p5", "p6", "p7"]);
  assert.equal(rows[0].verdict, "leak");
  assert.equal(rows[0].evidence, "reason=inconsistent");
  assert.equal(rows[1].verdict, null);
  assert.equal(rows[1].evidence, "");
  assert.equal(rows[6].verdict, "pass");
  assert.equal(auditRows(null).length, 7);
  // The sentinel is labelled per row so the table can explain its reading without hiding it (R1).
  assert.deepEqual(
    rows.filter((row) => row.sentinel).map((row) => row.id),
    ["p3"],
  );
  assert.equal(sentinelUntested(report({ probes: [probe("p3", "untested")] })), true);
  assert.equal(sentinelUntested(report({ probes: [probe("p3", "pass")] })), false);
  assert.equal(sentinelUntested(null), false);
});

test("the tier line counts only the untested probes that really dent the pass", () => {
  assert.equal(auditTierText(report(), counting), "audit.tier.passed");
  assert.equal(
    auditTierText(report({ tier: "passed-with-untested", probes: [probe("p3", "untested"), probe("p4", "untested")] }), counting),
    "audit.tier.passed-with-untested#1",
  );
  assert.equal(
    auditTierText(report({ tier: "passed-with-untested", probes: [probe("p3", "untested")] }), counting),
    "audit.tier.passed-with-untested#0",
  );
  assert.equal(auditTierText(report({ tier: "leak-found", probes: [probe("p2", "leak")] }), counting), "audit.tier.leak-found#1");
  assert.equal(auditTierText(report({ tier: "upstream-down", probes: [] }), counting), "audit.tier.upstream-down");
  assert.equal(auditTierText(null, counting), "audit.noResult");
  assert.equal(verdictTone("pass"), "ok");
  assert.equal(verdictTone("leak"), "bad");
  assert.equal(verdictTone("untested"), "warn");
});

test("headline defers to the audit while it is active", () => {
  // In standby the service is running but has no tunnel: without the audit branch this would read "not
  // serving", which is exactly what a passed audit says is fine.
  const t = ((key: string) => key) as unknown as Translate;
  const out = headline({ present: true, status: withAudit({}) }, t, "upstream");
  assert.equal(out.tone, "ok");
  assert.equal(out.text, "head.auditPassed");
  // A failed TUN still wins: it is a fact the audit cannot explain away.
  const broken = headline(
    { present: true, status: { ...withAudit({}), service: TUN_START_FAILED } },
    t,
    "upstream",
  );
  assert.equal(broken.text, "head.tunStartFailed");
});

// ---------------------------------------------------------------------------
// T2/T3 (2.3.1) — standby projection, one-meaning recovery entry, known leaks
// ---------------------------------------------------------------------------

test("standby is the audit holding the machine, not a broken tunnel", () => {
  // Running, audit active, no adapter: standby. The field snapshot looked exactly like this and the old
  // table painted it red.
  assert.ok(auditStandby(withAudit({ state: "leak-found" })));
  assert.ok(auditStandby(withAudit({ state: "checking", phase: "waiting-upstream" })));
  // A tunnel exists: the audit is not standing by any more.
  assert.ok(!auditStandby({ ...withAudit({ state: "passed" }), adapter: true }));
  // A real failed takeover stays a failure, never "expected".
  assert.ok(!auditStandby({ ...withAudit({ state: "leak-found" }), service: TUN_START_FAILED }));
  // No audit block at all (audit off): nothing to project.
  assert.ok(!auditStandby(snapshot({})));
});

test("a standby row loses its red and keeps its place", () => {
  // T2.2: controller/core/tun/recovery are expected blanks while standing by…
  for (const id of ["controller", "core", "tun", "recovery"]) {
    assert.equal(standbyTone(id, "bad", true), "idle", id);
  }
  // …and every other row keeps its honest tone.
  assert.equal(standbyTone("upstream", "bad", true), "bad");
  assert.equal(standbyTone("agent-compat", "warn", true), "warn");
  // Outside standby nothing is rewritten.
  assert.equal(standbyTone("tun", "bad", false), "bad");
});

test("the standby entry is the patch chain or nothing, never a spawn", () => {
  // A report with no leak offers nothing to patch.
  assert.equal(standbyPatch(withAudit({ state: "leak-found" }).audit), "");
  // A p2 leak has a real fix in this build — j4.1 — but only when the tunnel itself carries v6. 2.3.1 field,
  // 07:43: with `ipv6=false` the takeover started, re-checked, read the same leak and rolled back.
  assert.equal(
    standbyPatch({ ...withAudit({ state: "leak-found" }).audit, last: report({ probes: [probe("p2", "leak")] }) }),
    "",
  );
  assert.equal(
    standbyPatch(
      { ...withAudit({ state: "leak-found" }).audit, last: report({ probes: [probe("p2", "leak")] }) },
      true,
    ),
    "j4.1",
  );
  // A p6 leak is j4.3; a p3-only leak has no fixer here, so the button must say so instead of doing nothing.
  assert.equal(
    standbyPatch({ ...withAudit({ state: "leak-found" }).audit, last: report({ probes: [probe("p6", "leak")] }) }),
    "j4.3",
  );
  assert.equal(
    standbyPatch({ ...withAudit({ state: "leak-found" }).audit, last: report({ probes: [probe("p3", "leak")] }) }),
    "",
  );
});

test("a v6 leak the tunnel cannot carry says why instead of offering a loop", () => {
  const v6Leak = { ...withAudit({ state: "leak-found" }).audit, last: report({ probes: [probe("p2", "leak")] }) };
  assert.equal(standbyPatchCannotCarryV6(v6Leak, false), true);
  // Once the tunnel carries v6 there is nothing to explain — the entry is offered again.
  assert.equal(standbyPatchCannotCarryV6(v6Leak, true), false);
  // A p6 leak has its own fixer, so the v6 sentence must not pre-empt j4.3.
  const residue = { ...withAudit({ state: "leak-found" }).audit, last: report({ probes: [probe("p6", "leak")] }) };
  assert.equal(standbyPatchCannotCarryV6(residue, false), false);
  // No p2 leak at all, no v6 sentence.
  const clean = { ...withAudit({ state: "leak-found" }).audit, last: report({ probes: [probe("p3", "leak")] }) };
  assert.equal(standbyPatchCannotCarryV6(clean, false), false);
});

test("a known leak is matched on the evidence it displays, and a new one is not", () => {
  const p5 = probe("p5", "leak", { evidence: "public=1.2.3.4;exit=5.6.7.8", reason: "exit-mismatch" });
  const audit = {
    ...withAudit({ state: "leak-found" }).audit,
    knownLeaks: [
      { probe: "p5", fingerprint: "p5|exit-mismatch|public=1.2.3.4;exit=5.6.7.8", evidence: "public=1.2.3.4;exit=5.6.7.8", firstSeen: "2026-12-29 06:17:00" },
    ],
  };
  assert.deepEqual(knownLeakOf(audit, p5), { firstSeen: "2026-12-29 06:17:00" });
  // A different reading of the same probe is not the known one.
  const other = probe("p5", "leak", { evidence: "public=1.2.3.9;exit=5.6.7.8", reason: "exit-mismatch" });
  assert.equal(knownLeakOf(audit, other), null);
});

test("the WebRTC leak is said as a consequence, with both addresses", () => {
  const t = ((key: string, vars?: Record<string, string | number>) =>
    vars ? `${key}#${vars.public}/${vars.exit}` : key) as unknown as Translate;
  assert.equal(
    webrtcLeakSentence("public=1.2.3.4;exit=5.6.7.8;reason=exit-mismatch path=direct-udp", t),
    "audit.p5Note#1.2.3.4/5.6.7.8",
  );
});

test("G5 five-state capsule is a pure projection of the audit block", () => {
  // Gold only for a finished seven-pass report.
  const safe = withAudit({ state: "passed", last: report() });
  assert.deepEqual(statusZoneState(safe), { key: "safe", tone: "ok", gold: true });
  // An expired report or a passed-with-untested tier downgrades the capsule.
  const partial = withAudit({ state: "passed", last: report({ tier: "passed-with-untested" }) });
  assert.deepEqual(statusZoneState(partial).key, "partial");
  assert.equal(statusZoneState(partial).gold, false);
  assert.equal(statusZoneState(withAudit({ state: "passed", expired: true })).key, "partial");
  assert.equal(statusZoneState(withAudit({ state: "checking" })).key, "checking");
  assert.equal(statusZoneState(withAudit({ state: "patching" })).key, "checking");
  assert.equal(statusZoneState(withAudit({ state: "leak-found" })).key, "leak");
  assert.equal(statusZoneState(withAudit({ state: "upstream-down" })).key, "down");
  assert.equal(statusZoneState(withAudit({ state: "" })).key, "unknown");
  assert.equal(statusZoneState(null).gold, false);
});

test("G5 passed-with-untested wording is fixed and the check table keeps all seven rows", () => {
  const t = ((key: string, vars?: Record<string, string | number>) =>
    vars && typeof vars.n === "number" ? `${key}#${vars.n}` : key) as unknown as Translate;
  const oneUntested = report({
    tier: "passed-with-untested",
    probes: [
      probe("p1", "pass"),
      probe("p2", "pass"),
      probe("p3", "untested"),
      probe("p4", "pass"),
      probe("p5", "pass"),
      probe("p6", "pass"),
      probe("p7", "pass"),
    ],
  });
  assert.equal(auditTierText(oneUntested, t), "audit.tier.passed-with-untested#0");
  const rows = auditRows(oneUntested);
  assert.equal(rows.length, 7, "untested and leak rows are never folded away");
  assert.equal(rows[2].verdict, "untested");
  assert.equal(rows[2].sentinel, true);
  assert.equal(sentinelUntested(oneUntested), true);
  // The Chinese wording is pinned literally in the dictionary, not paraphrased by a view.
  const i18n = readFileSync(new URL("./i18n.tsx", import.meta.url), "utf8");
  assert.ok(i18n.includes('"audit.tier.passed-with-untested": "检查完成 · {n} 项未测"'));
});

test("I1 strong-kill card is wired live with the 2.3.2 wording and gate words intact", () => {
  const i18n = readFileSync(new URL("./i18n.tsx", import.meta.url), "utf8");
  const card = readFileSync(new URL("../components/ForceKillCard.tsx", import.meta.url), "utf8");
  const relay = readFileSync(new URL("../views/RelayCenter.tsx", import.meta.url), "utf8");
  const commands = readFileSync(new URL("../../../crates/le-gui/src/commands.rs", import.meta.url), "utf8");
  const keys = [...i18n.matchAll(/"(ck\.kill[^"]+|ck\.standbyPatchConfirm)":/g)].map((m) => m[1]);
  // 47 ck.kill* keys + ck.standbyPatchConfirm, each in both dictionaries — the 2.3.2 wording is not rewritten.
  // 6.0.1 added one (ck.killNoOfferHint); 6.0.2 added three (ck.killAction / ck.killActionV6 / ck.killDetailFold).
  assert.equal(keys.length, 94, "47 keys in English and 47 in Chinese");
  assert.ok(i18n.includes('"ck.killTitle": "强杀对面 TUN"'));
  assert.ok(i18n.includes('"ck.killReoffer": "重新申请"'));
  assert.ok(i18n.includes('"ck.killSkip.silenced": "你说过这次不用；本会话不再提这个设备与这个泄露的组合。"'));
  assert.ok(i18n.includes('"ck.killSkip.cooling": "5 分钟内刚执行过一次，下一次申请要等。"'));
  assert.ok(i18n.includes('"ck.killSkip.capped": "该设备这一小时已经用掉 3 次。"'));
  assert.ok(i18n.includes('"ck.killSkip.foreign-no-default-route": "机器上确实有对面的 TUN 设备，但它没握默认路由——删它止不住这条泄露，所以不提这一刀。"'));
  // Wiring, not display: the card sends the service's four words through the existing request_kill channel.
  for (const word of ['"approved"', '"rejected"', '"restore"', '"reoffer"']) {
    assert.ok(card.includes(`answerKill(${word})`), `card sends ${word}`);
  }
  assert.ok(card.includes("ipc.requestKill"), "card answers through the service-layer command");
  assert.ok(card.includes("armedKill ? void answerKill(\"approved\") : setArmedKill(true)"), "approve is armed on the first click");
  assert.ok(card.includes('skipReason === "silenced"') && card.includes('answerKill("reoffer")'), "refusal keeps the card and offers Ask again");
  assert.ok(card.includes('kill.state === "offered"'), "five elements are shown on offer");
  assert.ok(card.includes("ck.killIdentity") && card.includes("ck.killTrigger") && card.includes("ck.killCanFix") && card.includes("ck.killConsequence") && card.includes("ck.killQuota"), "all five elements present");
  assert.ok(!card.includes("disabled title={t(\"ck.killApproveTitle\")}"), "no display-only disabled buttons remain");
  // 6.0.2: the card is two plain lines by default and everything technical lives in a collapsed block; the
  // IPv6 sentence is gated on a p2 trigger so a p7 (foreign fake-IP pool) kill never contradicts itself.
  assert.ok(card.includes("triggerHasP2(kill.trigger)"), "the IPv6 sentence is asked about the trigger set first");
  assert.ok(card.includes('t("ck.killAction")') || card.includes("killConsequenceKey(kill)"), "the card says the action in one line");
  assert.ok(card.includes("<details") && card.includes('t("ck.killDetailFold")'), "the debug block is folded shut");
  assert.ok(!card.includes("zone.relay.unimplemented"), "card is no longer marked unimplemented");
  assert.ok(!card.includes("killOnlyDisplay") && !i18n.includes("killOnlyDisplay"), "display-only note removed");
  assert.ok(!relay.includes('id: "j4.8"'), "j4.8 is not listed as an unimplemented relay item any more");
  // GUI command accepts exactly the four decisions; approved must name the offered device.
  for (const word of ['"approved"', '"rejected"', '"restore"', '"reoffer"']) {
    assert.ok(commands.includes(word), `request_kill accepts ${word}`);
  }
  assert.ok(commands.includes('decision == "approved" && device.is_empty()'), "approved must name a device");
});

test("relay gate words: j4.1 and j4.3 never borrow the strong-kill no-leak sentence", () => {
  const relay = readFileSync(new URL("../views/RelayCenter.tsx", import.meta.url), "utf8");
  const i18n = readFileSync(new URL("./i18n.tsx", import.meta.url), "utf8");
  const j41 = relay.slice(relay.indexOf('id: "j4.1"'), relay.indexOf('id: "j4.3"'));
  const j43 = relay.slice(relay.indexOf('id: "j4.3"'), relay.indexOf('id: "j4.6"'));
  assert.ok(j41.length > 0 && j43.length > 0, "both relay rows are still listed");
  assert.ok(j41.includes("repair.gate.j41"), "j4.1 explains its own gate");
  assert.ok(j43.includes("repair.gate.j43"), "j4.3 explains its own gate");
  assert.ok(
    !j41.includes("ck.killSkip.no-leak") && !j43.includes("ck.killSkip.no-leak"),
    "the strong-kill no-leak sentence stays on the j4.8 card only",
  );
  // Pinned literally: the two gate sentences say what is missing, not that a kill was refused.
  assert.ok(i18n.includes('"repair.gate.j41": "未检测到可由隧道接管修复的泄露，暂不触发补位。"'));
  assert.ok(i18n.includes('"repair.gate.j43": "系统代理无死残留，暂不需清理。"'));
});

test("I1 gate words map to their own sentences; cooling, cap and refusal never collapse", () => {
  assert.equal(killSkipKey("cooling"), "ck.killSkip.cooling");
  assert.equal(killSkipKey("capped"), "ck.killSkip.capped");
  assert.equal(killSkipKey("silenced"), "ck.killSkip.silenced");
  assert.equal(killSkipKey("foreign-no-default-route"), "ck.killSkip.foreign-no-default-route");
  assert.equal(killSkipKey("restored"), "ck.killSkip.restored");
  assert.equal(killSkipKey("upstream-down"), "ck.killSkip.upstream-down");
  assert.equal(killSkipKey("patching"), "ck.killSkip.patching");
  assert.equal(killSkipKey("no-leak"), "ck.killSkip.no-leak");
  assert.equal(killSkipKey("no-foreign-device"), "ck.killSkip.no-foreign-device");
  assert.equal(killSkipKey("something-new"), "ck.killSkip.no-foreign-device");
  assert.equal(killResultKey("ok"), "ck.killResult.ok");
  assert.equal(killResultKey("rolled-back"), "ck.killResult.rolled-back");
  assert.equal(killResultKey("kill-failed"), "ck.killResult.kill-failed");
  assert.equal(killResultKey("refused"), "ck.killResult.refused");
});

test("I1 strong-kill is never automatable: the policy switch covers j4.1/j4.3 only", () => {
  const settings = readFileSync(new URL("../views/SettingsZone.tsx", import.meta.url), "utf8");
  const i18n = readFileSync(new URL("./i18n.tsx", import.meta.url), "utf8");
  assert.ok(settings.includes("zone.settings.killAlwaysAsk"), "the no-auto sentence stays visible in settings");
  assert.ok(i18n.includes('"zone.settings.killAlwaysAsk": "Strong-kill always asks first; there is no auto switch for it."'));
  assert.ok(i18n.includes('"zone.settings.killAlwaysAsk": "强杀永远先问，不提供自动开关。"'));
  const policy = settings.slice(settings.indexOf("zone.settings.patchPolicy"), settings.indexOf("zone.settings.checkTrigger"));
  // B3: the panel no longer prints j4.x codes; the auto switch still has to say what it automates.
  assert.ok(policy.includes("zone.settings.patchAutoNote"), "auto switch keeps its one-line explanation");
  assert.ok(
    i18n.includes('"zone.settings.patchAutoNote": "Whether a detected leak may take over on its own."'),
    "auto switch still describes leak takeover",
  );
  assert.ok(!/j4\.8|kill/i.test(policy.replace(/zone\.settings\.killAlwaysAsk/g, "")), "no auto switch for j4.8");
  assert.ok(settings.includes("const [autoPatch, setAutoPatch] = useState(false)"), "auto-patch switch exists for j4.1/j4.3 only");
});

test("H3 legacy nav is hidden, placeholder wording gone, no mihomo wording in the UI", () => {
  const i18n = readFileSync(new URL("./i18n.tsx", import.meta.url), "utf8");
  const nav = readFileSync(new URL("../components/ZoneNav.tsx", import.meta.url), "utf8");
  const app = readFileSync(new URL("../App.tsx", import.meta.url), "utf8");
  const linkZone = readFileSync(new URL("../views/LinkZone.tsx", import.meta.url), "utf8");
  const repairZone = readFileSync(new URL("../views/RepairZone.tsx", import.meta.url), "utf8");
  const systemZone = readFileSync(new URL("../views/SystemZone.tsx", import.meta.url), "utf8");
  assert.ok(!i18n.includes("zone.reserved"), "reserved placeholder key removed");
  assert.ok(!i18n.includes("zone.corePlaceholder"), "core placeholder key removed");
  // Exception: 核心管理区如实显示当前核心/回滚目标名（zone.core.rollbackMihomo）。
  const outsideCoreZone = i18n.replace(/"zone\.core\.rollbackMihomo":[^\n]*\n/g, "");
  assert.ok(!outsideCoreZone.includes("mihomo"), "no mihomo wording left outside core management");
  // I2 step two: the legacy layout and its rollback switch are deleted, not hidden.
  assert.ok(!app.includes('useState<"zones" | "legacy">'), "legacy layout state is gone");
  assert.ok(!app.includes("<TopNav"), "top navigation is no longer mounted");
  assert.ok(!app.includes("components/TopNav"), "top navigation is no longer imported");
  assert.ok(!nav.includes('t("zone.rollback")'), "one-step rollback switch is deleted");
  assert.ok(!nav.includes("onRollback"), "rollback callback is deleted");
  assert.ok(!i18n.includes('"zone.rollback"'), "rollback wording removed");
  assert.ok(!i18n.includes('"nav.overview"'), "legacy nav wording removed");
  for (const rel of ["../components/TopNav.tsx", "../views/Overview.tsx", "../views/Settings.tsx"]) {
    assert.ok(!existsSync(new URL(rel, import.meta.url)), `${rel} is deleted`);
  }
  // v6.0: at most two navigation levels. The third layer (the old `Diagnostics` corridor with its own
  // "← 返回" rail) is deleted, and every capability is mounted directly in one of the four zones.
  assert.ok(
    !existsSync(new URL("../views/Diagnostics.tsx", import.meta.url)),
    "the third navigation layer is deleted",
  );
  for (const name of ["Connections", "Rules"]) {
    assert.ok(linkZone.includes(`<${name}`), `${name} is mounted in 连接与规则`);
  }
  assert.ok(repairZone.includes("<Checks"), "Checks is mounted in 检查与修复");
  for (const name of ["Adapters", "Quality", "Upstream", "CoreManagement"]) {
    assert.ok(systemZone.includes(`<${name}`), `${name} is mounted in 设置与系统`);
  }
  for (const zone of [nav, app, linkZone, repairZone, systemZone]) {
    assert.ok(!zone.includes("zone.openDiagnostics"), "no `打开诊断子页` entry is left anywhere");
    assert.ok(!zone.includes("zone.checklist.projection"), "the repeated `唯一真相` tagline is gone");
  }
});

test("H4 compat on by default and a compat change triggers cache flush plus re-check", () => {
  const settings = readFileSync(new URL("../views/SettingsZone.tsx", import.meta.url), "utf8");
  const ipc = readFileSync(new URL("./ipc.ts", import.meta.url), "utf8");
  assert.ok(settings.includes("config?.agentCompat ?? true"), "compat defaults on in the draft");
  assert.ok(settings.includes("ipc.flushDnsCache()"), "OS DNS cache is flushed on compat change");
  assert.ok(settings.includes("ipc.requestAudit()"), "a fresh check is requested on compat change");
  assert.ok(settings.includes('t("zone.settings.recheckNotice")'), "re-check is announced, not silent");
  assert.ok(ipc.includes("auditMaxAgeS?: number"), "expiry is configurable");
  assert.ok(ipc.includes("autoPatch?: boolean"), "patch policy is configurable");
});


// ---- K / L / M ------------------------------------------------------------------------------

const repo = new URL("../../../", import.meta.url);
const rust = (rel: string) => readFileSync(new URL(rel, repo), "utf8");

test("K1 one takeover button in overview and relay center, from the same status source", () => {
  const overview = readFileSync(new URL("../views/StatusOverview.tsx", import.meta.url), "utf8");
  const relay = readFileSync(new URL("../views/RelayCenter.tsx", import.meta.url), "utf8");
  const control = readFileSync(new URL("../components/TakeoverControl.tsx", import.meta.url), "utf8");
  const app = readFileSync(new URL("../App.tsx", import.meta.url), "utf8");
  const ipc = readFileSync(new URL("./ipc.ts", import.meta.url), "utf8");
  assert.ok(overview.includes("<TakeoverControl") && relay.includes("<TakeoverControl"), "one shared control in both zones");
  assert.ok(control.includes("takeoverIntent(status)") && control.includes("takeoverBusy(status)"), "pure status projection");
  assert.ok(app.includes("ipc.requestTakeover(intent)"), "one request path");
  assert.ok(ipc.includes('invoke<RecoveryDto>("request_takeover"'), "IPC command name");
  assert.ok(rust("crates/le-gui/src/commands.rs").includes("pub fn request_takeover"), "GUI command registered");
  assert.ok(rust("crates/le-gui/src/main.rs").includes("commands::request_takeover"));
  const snap = { takeover: { phase: "standby" } } as never;
  assert.equal(takeoverIntent(snap), "takeover");
  assert.equal(takeoverIntent({ takeover: { phase: "entering" } } as never), "takeover");
  assert.equal(takeoverIntent({ takeover: { phase: "taken-over" } } as never), "release");
  assert.equal(takeoverIntent({ takeover: { phase: "releasing" } } as never), "release");
});

test("K2/K5/K6 state machine, 30s ceiling, intent mismatch and the four log lines", () => {
  const core = rust("crates/le-core/src/takeover.rs");
  const supervisor = rust("crates/le-service/src/supervisor.rs");
  assert.ok(core.includes("pub const TAKEOVER_TIMEOUT_MS: u64 = 30_000"), "30 s ceiling");
  assert.ok(core.includes("(Entering, Fail | Timeout) => Some(Standby)"), "failure and timeout go back to standby");
  assert.ok(core.includes("(Releasing, ReleaseDone | Fail | Timeout) => Some(Standby)"));
  assert.ok(core.includes("(TakeoverState::Standby, TakeoverEvent::VerifyOk), None"), "no shortcut to taken-over");
  assert.ok(supervisor.includes('format!("takeover-{event}")'), "all four lines share the takeover- prefix");
  for (const event of ["enter", "step", "result", "release"]) {
    assert.ok(supervisor.includes(`logs, "${event}",`) || supervisor.includes(`logs, "step",`) && event === "step"
      || supervisor.includes(`"${event}"`), `takeover-${event} is emitted`);
  }
  assert.ok(supervisor.includes("timeout-30s") && supervisor.includes("takeover_rollback"), "timeout rolls back");
  assert.ok(supervisor.includes("boot_restore_pending") && rust("crates/le-core/src/paths.rs").includes("takeover_intent_file"), "intent persisted and restored");
  const mismatch = { takeover: { intent: "takeover", phase: "standby", reason: "strong-kill consent required" } } as never;
  assert.equal(takeoverMismatchText(mismatch), "意图接管·实际待机：strong-kill consent required");
  assert.equal(takeoverMismatchText({ takeover: { intent: "release", phase: "standby" } } as never), "");
});

test("K4 active takeover never bypasses the strong-kill offer or a closed gate", () => {
  const supervisor = rust("crates/le-service/src/supervisor.rs");
  assert.ok(supervisor.includes("fn takeover_kill_gate"), "gate function exists");
  assert.ok(supervisor.includes("self.takeover_kill_gate(status)"), "entering checks the gate");
  assert.ok(supervisor.includes("强杀申请待点头") && supervisor.includes("强杀门控未放行"));
  assert.ok(supervisor.includes('request.decision_word() == "rejected"'), "a refusal cancels the pending takeover");
  assert.ok(supervisor.includes("\"cooling\" | \"capped\" | \"silenced\""));
  assert.ok(readFileSync(new URL("../components/ForceKillCard.tsx", import.meta.url), "utf8").includes("requestKill"), "five-element offer still answered via the existing kill channel");
});

test("v6.1.2: the standby pill speaks plain words, drops device paths and may wrap inside the hero card", () => {
  const raw =
    "强杀申请待点头：Meta Tunnel / SWD\\WINTUN\\{010D0380-52C9-0B18-1D42-1D02AE8B4374} / foreign-holder,route-holds-default";
  const text = plainReasonText(raw);
  assert.ok(text.includes("Meta Tunnel"), `keeps who holds the route: ${text}`);
  assert.ok(
    !text.includes("SWD") && !text.includes("{") && !text.includes("WINTUN") && !text.includes("route-holds-default"),
    `no device path, GUID or evidence codes reach the pill: ${text}`,
  );
  const mismatch = { takeover: { intent: "takeover", phase: "standby", reason: raw } } as never;
  const pill = takeoverMismatchText(mismatch);
  assert.ok(pill.startsWith("意图接管·实际待机：") && pill.includes("Meta Tunnel"), pill);
  assert.ok(!/SWD|WINTUN|\{[0-9A-Fa-f-]+\}|foreign-holder/i.test(pill), pill);

  const primitives = readFileSync(new URL("../components/Primitives.tsx", import.meta.url), "utf8");
  assert.ok(primitives.includes("className?: string"), "Tag accepts a caller class");
  const control = readFileSync(new URL("../components/TakeoverControl.tsx", import.meta.url), "utf8");
  assert.ok(
    control.includes("whitespace-normal") && control.includes("break-words") && control.includes("max-w-full"),
    "the long pill wraps inside the card instead of stretching the hero row",
  );

  // v6.1.2: the takeover after a kill consent is driven by the snapshot, not by one fixed 3.2 s timer.
  const app = readFileSync(new URL("../App.tsx", import.meta.url), "utf8");
  assert.ok(app.includes("driveTakeoverAfterKill"), "consent hands over to the snapshot-driven driver");
  assert.ok(!app.includes("}, 3200)"), "the single 3.2 s timer is gone");
  assert.ok(app.includes("gateClear") && app.includes('=== "entering"'), "the driver waits for the gate and stops when entering");
});

function snapshotDto(over: Partial<SnapshotDto> = {}): SnapshotDto {
  return {
    root: "C:/ProgramData/LocalEgress",
    version: "6.1.3",
    status: snapshot({}),
    statusPresent: true,
    statusError: "",
    serviceRunning: true,
    statusAgeSec: 0,
    ...over,
  };
}

function fillT(templates: Record<string, string>): Translate {
  return ((key: string, vars?: Record<string, string | number>) => {
    const template = templates[key] ?? key;
    return vars
      ? template.replace(/\{(\w+)\}/g, (match, name: string) => (name in vars ? String(vars[name]) : match))
      : template;
  }) as unknown as Translate;
}

test("v6.1.3: a stopped service outranks a stale checking snapshot in the headline and title-bar orb", () => {
  const t = fillT({
    "bento.head.serviceStopped": "服务未运行 · 当前显示的是 {time} 的旧快照",
    "ov.serviceNotRunning": "LocalEgress 服务未运行，请先点「启动服务」再操作。",
  });
  const stale = snapshotDto({
    serviceRunning: false,
    statusAgeSec: 58_000,
    status: snapshot({
      time: "2027-01-01 04:51:35",
      service: "running",
      audit: {
        ...snapshot({}).audit,
        state: "checking",
        kill: { state: "offered", device: "SWD\\WINTUN\\{X}", deviceName: "Meta Tunnel" } as never,
      },
    }),
  });

  assert.equal(snapshotClock(stale), "04:51:35");
  assert.equal(serviceStoppedHeadline(stale, t), "服务未运行 · 当前显示的是 04:51:35 的旧快照");
  assert.equal(titleOrbTone(stale), "stopped", "a stopped service is grey, never green");
  assert.equal(takeoverServiceGate(stale, t), "LocalEgress 服务未运行，请先点「启动服务」再操作。");

  const running = snapshotDto({
    serviceRunning: true,
    status: stale.status,
  });
  assert.equal(serviceStoppedHeadline(running, t), null, "when the service runs, checking may speak again");
  assert.equal(takeoverServiceGate(running, t), null, "a running service may continue to the kill offer");

  const takenOver = snapshotDto({
    serviceRunning: false,
    status: snapshot({ takeover: { phase: "taken-over" } as never }),
  });
  assert.equal(
    titleOrbTone({ ...takenOver, serviceRunning: true }),
    "warn",
    "v6.1.4: a taken-over snapshot without an agreeing evidence chain is amber, not green",
  );
  assert.equal(titleOrbTone(takenOver), "stopped", "the old taken-over snapshot cannot keep a green orb");

  const app = readFileSync(new URL("../App.tsx", import.meta.url), "utf8");
  const gateAt = app.indexOf("takeoverServiceGate(snapshot, t)");
  const killAt = app.indexOf('kill?.state === "offered"');
  assert.ok(gateAt > 0 && killAt > gateAt, "the service gate runs before the old strong-kill modal");
  assert.ok(!app.includes("} catch {\n        continue;"), "the driver no longer swallows read failures");
  const overview = readFileSync(new URL("../views/StatusOverview.tsx", import.meta.url), "utf8");
  assert.ok(overview.includes("staleHeadline ??") && overview.includes("onStartService"), "overview leads with the stale headline and offers Start service");
});

test("v6.1.3: the post-kill driver bumps the epoch only when its signature really changes", () => {
  const base = snapshotDto({
    status: snapshot({
      time: "2027-01-01 04:51:35",
      takeover: { phase: "standby" } as never,
      audit: { ...snapshot({}).audit, kill: { state: "offered" } as never },
    }),
  });
  const same = snapshotDto({ status: { ...base.status } });
  assert.equal(snapshotDriveSignature(base), snapshotDriveSignature(same));

  const phaseChanged = snapshotDto({
    status: { ...base.status, takeover: { phase: "entering" } as never },
  });
  const killChanged = snapshotDto({
    status: { ...base.status, audit: { ...base.status.audit, kill: { state: "done" } as never } },
  });
  const timeChanged = snapshotDto({ status: { ...base.status, time: "2027-01-01 04:51:37" } });
  const stopped = { ...base, serviceRunning: false };
  for (const other of [phaseChanged, killChanged, timeChanged, stopped]) {
    assert.notEqual(snapshotDriveSignature(base), snapshotDriveSignature(other));
  }
});

test("v6.1.3: the post-kill driver exits early with a reason and keeps the 30 s ceiling", () => {
  const liveBase = {
    serviceRunning: true,
    failures: 0,
    elapsedMs: 1000,
    unchangedMs: 1000,
    requestPending: true,
  };
  assert.equal(takeoverDriveExit({ ...liveBase, serviceRunning: false }), "service-stopped");
  assert.equal(takeoverDriveExit({ ...liveBase, failures: 3 }), "snapshot-failed");
  assert.equal(takeoverDriveExit({ ...liveBase, failures: 2 }), null);
  assert.equal(takeoverDriveExit({ ...liveBase, unchangedMs: TAKEOVER_DRIVE_UNCHANGED_MS - 1 }), null);
  assert.equal(takeoverDriveExit({ ...liveBase, unchangedMs: TAKEOVER_DRIVE_UNCHANGED_MS }), "unchanged");
  assert.equal(
    takeoverDriveExit({ ...liveBase, unchangedMs: TAKEOVER_DRIVE_UNCHANGED_MS, requestPending: false }),
    null,
    "a frozen snapshot alone is not enough while no request is pending",
  );
  assert.equal(
    takeoverDriveExit({ ...liveBase, unchangedMs: 0, requestPending: false, elapsedMs: TAKEOVER_DRIVE_MAX_MS - 1 }),
    null,
  );
  assert.equal(
    takeoverDriveExit({ ...liveBase, unchangedMs: 0, requestPending: false, elapsedMs: TAKEOVER_DRIVE_MAX_MS }),
    "timeout",
  );
});

test("L1-L5: per-probe repair cards, three tiers, aligned j numbers, no fix-all switch", () => {
  const status = { audit: { kill: { state: "skipped", skipReason: "no-leak" } } } as never;
  const config = { ipv6: true } as never;
  const expect = (probe: string, tier: number, action: string, j: string) => {
    const card = repairCardFor(probe, status, config);
    assert.equal(card.tier, tier, `${probe} tier`);
    assert.equal(card.action, action, `${probe} action`);
    assert.ok(card.j === j, `${probe} j number`);
    return card;
  };
  expect("p5", 1, "takeover", "接管");
  expect("p6", 1, "patch:j4.3", "j4.3");
  expect("p7", 1, "compat", "compat");
  const p2 = expect("p2", 2, "patch:j4.1", "j4.1 / j4.8");
  assert.ok(p2.twoStep, "L2 requires consent");
  assert.ok(p2.chance && p2.rollback, "L2 names probability, side effects and rollback");
  for (const probe of ["p1", "p3", "p4"]) {
    const card = expect(probe, 3, "", "");
    assert.equal(card.twoStep, false);
    assert.ok(card.what && card.why && card.where, "L3 teaches all three parts");
  }
  expect("upstream", 3, "", "");
  const offered = repairCardFor("p2", { audit: { kill: { state: "offered" } } } as never, config);
  assert.equal(offered.action, "open-relay", "an open strong-kill offer goes back to its card");
  assert.equal(repairCardFor("foreign", status, config).tier, 2);
  const i18n = readFileSync(new URL("./i18n.tsx", import.meta.url), "utf8");
  assert.ok(!/一键修复全部|fix everything in one click/i.test(i18n), "no fix-all promise (L5)");
  const checklist = readFileSync(new URL("../views/Checklist.tsx", import.meta.url), "utf8");
  assert.ok(checklist.includes("<RepairCard") && checklist.includes('probe={row.id}'), "one card per leaked row");
  assert.ok(checklist.includes('probe="foreign"') && checklist.includes('probe="upstream"'));
});

test("L6 a lookup answered by another tunnel is not blamed on compatibility (foreign-fake-ip)", () => {
  const config = { ipv6: true, agentCompat: false } as never;
  // p7 with the compat switch off would normally offer "turn compatibility on" …
  const plain = repairCardFor("p7", null, config);
  assert.equal(plain.action, "compat");
  assert.equal(plain.tier, 1);
  // … but when the evidence says the answer came from a competing TUN's fake-ip pool, compatibility
  // cannot be the cause: the card must point at that tunnel (j4.8 offer) instead.
  const foreign = repairCardFor("p7", null, config, "foreign-fake-ip");
  assert.equal(foreign.id, "p7foreign");
  assert.equal(foreign.action, "open-relay");
  assert.equal(foreign.tier, 2);
  assert.ok(foreign.j === "j4.8", "points at the strong-kill offer, not the compat switch");
  // Thank-you path: the overview advice card reads the same reason from the probe row.
  const overview = readFileSync(new URL("../views/StatusOverview.tsx", import.meta.url), "utf8");
  assert.ok(overview.includes("reason=foreign-fake-ip"), "overview passes the machine reason through");
});

test("v5.0 routing-rules card shows the preset, the rule count and the reload read-back", () => {
  const core = readFileSync(new URL("../views/CoreManagement.tsx", import.meta.url), "utf8");
  const i18n = readFileSync(new URL("./i18n.tsx", import.meta.url), "utf8");
  const apply = readFileSync(new URL("../../../crates/le-gui/src/apply.rs", import.meta.url), "utf8");
  assert.ok(core.includes(".readRules()"), "the card reads the rule set through the service-side DTO");
  assert.ok(core.includes(".reloadConfigs()"), "one button reloads the rendered config");
  assert.ok(core.includes("reload.verified.join"), "the read-back is shown, not just an OK message");
  assert.ok(core.includes("ruleList.length > RULE_PREVIEW"), "first N rules stay collapsed behind 展开全部");
  assert.ok(apply.includes('verified.push(format!("rules={}"'), "the reload report carries the rules read back from GET /configs");
  assert.ok(i18n.includes('"zone.core.rules": "分流规则"'));
  assert.ok(i18n.includes('"zone.core.rulesReload": "重载规则"'));
});

test("M1-M5 standby never shows old numbers, freshness is honest, curve gaps stay gaps", () => {
  const liveView = readFileSync(new URL("../components/LiveOverview.tsx", import.meta.url), "utf8");
  assert.ok(liveView.includes('t("m.standby")'), "standby has its own no-data sentence");
  assert.ok(!liveView.includes("invoke("), "GUI never calls the controller directly (M5)");
  assert.ok(rust("crates/le-service/src/live.rs").includes("pub const SAMPLE_PERIOD: Duration = Duration::from_secs(1)"));
  assert.ok(rust("crates/le-service/src/live.rs").includes("ControllerClient::with_timeout"), "bounded sampling cannot stall the heartbeat");

  const takenOver = {
    takeover: { phase: "taken-over", verify: "ok" },
    live: {
      ok: true,
      source: "controller · /traffic",
      updatedAt: "20:00:10",
      upBps: 100,
      downBps: 200,
      adapterName: "LocalEgress-TUN",
      adapterIfIndex: 35,
      defaultRouteOwner: "LocalEgress-TUN (ifIndex 35) · our tunnel",
      verifyResult: "ok",
    },
    audit: { state: "passed", expired: false, last: { tier: "passed" } },
  } as never;
  assert.equal(liveFreshness(takenOver, new Date(2026, 11, 29, 20, 0, 12)), "fresh");
  assert.equal(liveFreshness(takenOver, new Date(2026, 11, 29, 20, 0, 20)), "stale", ">5 s is stale");
  // The service stamps `live.updatedAt` with `local_stamp()` (`YYYY-MM-DD HH:MM:SS`), so freshness must read
  // the clock part of a full stamp — otherwise a one-second-old reading is reported as 数据过期.
  const fullStamp = {
    ...takenOver,
    live: { ...(takenOver as never as { live: object }).live, updatedAt: "2026-12-29 20:00:10" },
  } as never;
  assert.equal(liveFreshness(fullStamp, new Date(2026, 11, 29, 20, 0, 12)), "fresh");
  assert.equal(liveFreshness(fullStamp, new Date(2026, 11, 29, 20, 0, 20)), "stale");
  assert.equal(liveFreshness({ ...takenOver, live: { ...(takenOver as never as { live: object }).live, ok: false, error: "GET /traffic: timeout" } } as never), "unavailable");
  assert.equal(takeoverEvidenceOk(takenOver), true);
  assert.equal(capsuleGold(takenOver), true, "gold only when the M3 chain agrees with a passing audit");
  const degraded = { ...takenOver, live: { ...(takenOver as never as { live: object }).live, defaultRouteOwner: "Ethernet (ifIndex 9) · not our tunnel" } };
  assert.equal(takeoverEvidenceOk(degraded as never), false, "route mismatch degrades (M3)");
  assert.equal(capsuleGold(degraded as never), false, "a degraded chain removes gold from the capsule");

  const samples = [
    { time: "20:00:01", up: 1, down: 2 },
    { time: "20:00:02", up: 3, down: 4 },
    { time: "20:00:09", up: 9, down: 10 },
    { time: "20:00:10", up: 11, down: 12 },
  ];
  const segments = curveSegments(samples);
  assert.equal(segments.length, 2, "a 7 s gap breaks the line instead of interpolating");
  assert.equal(segments[0].length, 2);
  assert.equal(segments[1].length, 2);
  // A curve fed with full stamps (older status files, hand-edited samples) still draws one line, not dots.
  const fullStampSegments = curveSegments([
    { time: "2026-12-29 20:00:01", up: 1, down: 2 },
    { time: "2026-12-29 20:00:02", up: 3, down: 4 },
  ]);
  assert.equal(fullStampSegments.length, 1);
  assert.equal(fullStampSegments[0].length, 2);
});

// ---------------------------------------------------------------------------
// v5.1 — the 30 s confirmation window, and the "not a dead end" hints
// ---------------------------------------------------------------------------

test("the confirm window arms only on a transition into taken-over, never on a machine that already was", () => {
  // The very first poll of a session has no previous phase: a takeover that was already live before the
  // window opened must not start a countdown nobody asked for.
  assert.equal(takeoverJustLanded("", "taken-over"), false);
  assert.equal(takeoverJustLanded(undefined, "taken-over"), false);
  assert.equal(takeoverJustLanded(null, "taken-over"), false);
  // The one real arm: standby → entering → taken-over, polled while the window is open.
  assert.equal(takeoverJustLanded("standby", "entering"), false);
  assert.equal(takeoverJustLanded("entering", "taken-over"), true);
  // Re-polling a live takeover is not a new landing, and leaving it is not one either.
  assert.equal(takeoverJustLanded("taken-over", "taken-over"), false);
  // A release that failed and fell back to `taken-over` *is* a live tunnel again with nobody having looked
  // at it, so the window re-arms: the protection belongs to the machine, not to the click.
  assert.equal(takeoverJustLanded("releasing", "taken-over"), true);
  assert.equal(takeoverJustLanded("taken-over", "releasing"), false);

  const at = 1_700_000_000_000;
  const window = beginConfirm(at);
  assert.equal(confirmRemaining(window, at), TAKEOVER_CONFIRM_SECONDS);
  assert.equal(confirmRemaining(window, at + 1_000), 29);
  assert.equal(confirmRemaining(window, at + 29_999), 1);
  assert.equal(confirmRemaining(window, at + 30_000), 0);
  assert.equal(confirmRemaining(window, at + 300_000), 0, "never negative");
  assert.equal(confirmVerdict(window, "taken-over", at + 30_000), "expired");
  assert.equal(confirmVerdict(window, "taken-over", at + 29_000), "running");
});

test("the window releases exactly once at 30 s, and a hand release, a tray quit or 保留 never double-fire", () => {
  // A tiny loop that mirrors App: expired → clear the window and fire; cancelled → clear and do nothing.
  const run = (phaseAt: (now: number) => string, until: number) => {
    let window: ReturnType<typeof beginConfirm> | null = beginConfirm(0);
    let releases = 0;
    const seen: string[] = [];
    for (let now = 0; now <= until; now += 1_000) {
      if (!window) break;
      const verdict = confirmVerdict(window, phaseAt(now), now);
      seen.push(verdict);
      if (verdict === "expired") {
        window = null;
        releases += 1;
      } else if (verdict === "cancelled") {
        window = null;
      }
    }
    return { releases, seen };
  };

  const plain = run(() => "taken-over", 60_000);
  assert.equal(plain.releases, 1, "one release, at the 30 s mark");
  assert.deepEqual(plain.seen.slice(0, 2), ["running", "running"]);
  assert.equal(plain.seen.at(-1), "expired");

  // 保留: the user took responsibility, so a long-lived window never expires.
  const kept = { ...beginConfirm(0), kept: true };
  assert.equal(confirmVerdict(kept, "taken-over", 999_999_999), "kept");
  assert.equal(confirmRemaining(kept, 999_999_999), 0);

  // Hand release / tray quit at 10 s: phase leaves taken-over, the timer is cancelled, nothing fires.
  const manual = run((now) => (now < 10_000 ? "taken-over" : "releasing"), 60_000);
  assert.equal(manual.releases, 0);
  assert.equal(manual.seen.at(-1), "cancelled");

  // An enter that never verified reads standby: cancelled as well, never a release on a machine we never held.
  const never = run((now) => (now < 5_000 ? "taken-over" : "standby"), 60_000);
  assert.equal(never.releases, 0);
});

test("a fault row carries one human next step, and an ok row carries none", () => {
  const t = ((key: string) => key) as unknown as Translate;

  assert.equal(checkNextStep("rival-tun", "bad", t), "ck.next.rival");
  assert.equal(checkNextStep("tun", "bad", t), "ck.next.tun");
  assert.equal(checkNextStep("service", "bad", t), "ck.next.service");
  assert.equal(checkNextStep("core", "bad", t), "ck.next.core");
  assert.equal(checkNextStep("controller", "bad", t), "ck.next.controller");
  assert.equal(checkNextStep("tun", "ok", t), "", "a passing row gets no advice");
  assert.equal(checkNextStep("hotspot", "warn", t), "", "rows without a next step stay quiet");

  assert.equal(probeNextStep("p7", "leak", "sample=claude.ai=198.18.0.13;reason=foreign-fake-ip", t), "ck.next.foreignFake");
  assert.equal(probeNextStep("p7", "leak", "sample=claude.ai=100.99.0.13;reason=fake-ip-answered", t), "ck.next.p7Leak");
  assert.equal(probeNextStep("p1", "untested", "", t), "ck.next.untested");
  assert.equal(probeNextStep("p3", "untested", "", t), "", "the sentinel explains itself elsewhere");
  assert.equal(probeNextStep("p5", "pass", "", t), "");
  assert.equal(probeNextStep("p2", "leak", "reason=exit-ip", t), "", "a plain leak keeps its repair card");
});

// ---- v6.0.3: release close-out ----------------------------------------------------------------

test("v6.0.3: a v6 leak on a v4-only tunnel hands over a real destination, never a dead takeover", () => {
  const v4 = { ipv6: false } as never;
  const v6 = { ipv6: true } as never;
  const noOffer = { audit: { kill: { state: "skipped", skipReason: "no-leak" } } } as never;
  // The old answer here was `takeover`, which the service answered by taking over, re-reading the same leak
  // and rolling back — the "去修" that looked like it did nothing.
  const guided = repairCardFor("p2", noOffer, v4);
  assert.equal(guided.action, "ipv6-guide", "no v6 path means the adapter switch, not a takeover");
  assert.equal(guided.twoStep, false, "opening a system panel needs no second click");
  assert.equal(repairCardFor("p2", noOffer, v6).action, "patch:j4.1", "a v6-carrying tunnel still patches");
  assert.equal(
    repairCardFor("p2", { audit: { kill: { state: "offered" } } } as never, v4).action,
    "open-relay",
    "an open strong-kill offer still wins",
  );

  // The three views that used to hide or expose developer text.
  const relay = readFileSync(new URL("../views/RelayCenter.tsx", import.meta.url), "utf8");
  const overview = readFileSync(new URL("../views/StatusOverview.tsx", import.meta.url), "utf8");
  const checks = readFileSync(new URL("../views/Checks.tsx", import.meta.url), "utf8");
  const card = readFileSync(new URL("../components/RepairCard.tsx", import.meta.url), "utf8");
  const app = readFileSync(new URL("../App.tsx", import.meta.url), "utf8");
  const i18n = readFileSync(new URL("./i18n.tsx", import.meta.url), "utf8");

  assert.ok(relay.includes('items.filter((item) => item.state !== "unimplemented")'), "placeholder cards are hidden");
  assert.ok(relay.includes('<details className="px-2 pb-1 pt-1.5"') && relay.includes('t("zone.relay.techFold")'));
  assert.ok(!relay.includes("font-mono"), "no j-number in mono on the surface any more");
  assert.ok(!relay.includes("zone.relay.unimplemented"), "the unimplemented tag is gone with the cards");
  assert.ok(!i18n.includes("2.3.1 真机 07:43"), "the internal field diary is removed from the dictionary");
  assert.ok(i18n.includes('"common.openAdapter": "打开网络适配器设置"'));
  assert.ok(card.includes('spec.action === "ipv6-guide"') && card.includes("openAdapterSettings"), "the card opens the adapter list");
  assert.ok(overview.includes("advice.action === \"ipv6-guide\"") && overview.includes("openAdapterSettings"));
  assert.ok(overview.includes("rivalUp"), "two TUNs online can never be badged 独占中");
  assert.ok(checks.includes("openAdapterSettings"), "the v6 row opens the adapter list");
  assert.ok(!checks.includes("onClick={() => undefined}"), "no dead button is left on the checks page");
  assert.ok(app.includes("killConsent") && app.includes("approveKillAndTakeOver"), "the kill consent lives in the main flow");
  assert.ok(i18n.includes('"kill.confirmRun": "删掉它并接管"'));
  assert.ok(rust("crates/le-gui/src/commands.rs").includes("pub fn open_adapter_settings"));
  assert.ok(rust("crates/le-gui/src/main.rs").includes("commands::open_adapter_settings"), "GUI command registered");
});

test("v6.0.3: the stage band walks the service's own steps, and standby after entering is a failure", () => {
  assert.equal(takeoverStageKey({ takeover: { phase: "standby" } } as never, "takeover"), "start");
  assert.equal(
    takeoverStageKey({ takeover: { phase: "standby", verify: "verify-failed" } } as never, "takeover"),
    "failed",
    "a verify that did not pass is a failure, not a fresh start",
  );
  assert.equal(takeoverStageKey({ takeover: { phase: "entering", steps: ["kill-gate: clear"] } } as never, "takeover"), "kill");
  assert.equal(
    takeoverStageKey({ takeover: { phase: "entering", steps: ["kill-gate: clear", "spawn: ok"] } } as never, "takeover"),
    "start",
  );
  assert.equal(
    takeoverStageKey({ takeover: { phase: "entering", steps: ["kill-gate: clear", "spawn: ok", "verify: ok"] } } as never, "takeover"),
    "verify",
  );
  assert.equal(takeoverStageKey({ takeover: { phase: "taken-over" } } as never, "takeover"), "done");
  assert.equal(takeoverStageKey({ takeover: { phase: "releasing" } } as never, "release"), "start");
  assert.equal(takeoverStageKey({ takeover: { phase: "standby" } } as never, "release"), "done");
  // The band the window raises reads those four sentences, not the raw step log.
  const app = readFileSync(new URL("../App.tsx", import.meta.url), "utf8");
  assert.ok(app.includes("takeoverStageKey") && app.includes('t("stage.takeoverStep.verify")'));
  assert.ok(!app.includes("接管请求已发出"), "the grey one-liner the review flagged is gone");
  const control = readFileSync(new URL("../components/TakeoverControl.tsx", import.meta.url), "utf8");
  assert.ok(!control.includes("steps.map"), "raw `kill-gate: …` steps no longer reach the surface");
});

test("v6.1.0: a guarded takeover blocks public IPv6 only, says so, and restores on every exit", () => {
  // The window reads the service's word, never its own guess.
  assert.equal(publicV6Guarded({ takeover: { phase: "taken-over", ipv6Guard: "blocked" } } as never), true);
  assert.equal(publicV6Guarded({ takeover: { phase: "standby", ipv6Guard: "blocked" } } as never), false, "standby is not guarded");
  assert.equal(publicV6Guarded({ takeover: { phase: "taken-over", ipv6Guard: "failed:com" } } as never), false, "a failed rule is not 'blocked'");
  assert.equal(publicV6Guarded({ takeover: { phase: "taken-over", ipv6Guard: "off" } } as never), false, "a v6-carrying tunnel has no block");
  // Only the single reading the block itself explains is folded away; a second leak stays visible.
  assert.equal(guardCoveredLeak(["p2"], true), true);
  assert.equal(guardCoveredLeak(["p2", "p7"], true), false);
  assert.equal(guardCoveredLeak(["p2"], false), false);
  assert.equal(guardCoversLeaks({ takeover: { phase: "taken-over", ipv6Guard: "blocked" }, audit: { state: "leak-found", last: { probes: [] } } } as never), false, "an empty report covers nothing");

  // Rust: the block is one named outbound rule on 2000::/3, and the three local ranges are excluded by shape.
  const guard = rust("crates/le-core/src/win/ipv6_guard.rs");
  assert.ok(guard.includes('pub const PUBLIC_V6: &str = "2000::/3"'), "global unicast only");
  assert.ok(guard.includes('pub const RULE_NAME: &str = "LocalEgress-Block-IPv6-Temp"'));
  for (const range of ["::1", "fe80::", "fc00::"]) {
    assert.ok(guard.includes(`("${range}"`), `${range} is on the protected list`);
  }
  assert.ok(guard.includes("NET_FW_RULE_DIR_OUT") && guard.includes("NET_FW_ACTION_BLOCK"), "outbound block, not a binding flip");
  assert.ok(!guard.includes("ms_tcpip6"), "no adapter binding is touched (there is no binding state to restore)");
  assert.ok(guard.includes("a_live_block_stops_a_public_v6_handshake"), "the live proof is part of the module");
  assert.ok(guard.includes("#[ignore"), "and it never fires during a normal gate");

  // Service: applied on enter when the tunnel carries v4 only, cleared on release, rollback, stop and boot.
  const supervisor = rust("crates/le-service/src/supervisor.rs");
  assert.ok(supervisor.includes("fn guard_public_ipv6(") && supervisor.includes("fn restore_public_ipv6("));
  assert.ok(supervisor.includes("if settings.ip.ipv6 {"), "a v6-carrying tunnel is left alone");
  assert.ok(supervisor.includes("self.guard_public_ipv6(settings, status, logs, by)"), "installed on enter");
  assert.equal(
    (supervisor.match(/self\.restore_public_ipv6\(/g) ?? []).length,
    4,
    "release, rollback, stop and the boot sweep all remove it",
  );
  assert.ok(supervisor.includes('("action", "clear")'), "the removal is in the evidence stream");

  // UI: the overview and the orb both read the same flag, and the copy is one plain sentence.
  const overview = readFileSync(new URL("../views/StatusOverview.tsx", import.meta.url), "utf8");
  const app = readFileSync(new URL("../App.tsx", import.meta.url), "utf8");
  const i18n = readFileSync(new URL("./i18n.tsx", import.meta.url), "utf8");
  assert.ok(overview.includes("publicV6Guarded(status)") && overview.includes('t("bento.head.guarded")'));
  assert.ok(overview.includes('t("bento.desc.guarded")'), "the plain sentence says what is off and when it returns");
  const derive = readFileSync(new URL("./derive.ts", import.meta.url), "utf8");
  assert.ok(
    app.includes("titleOrbTone(snapshot)") &&
      derive.includes("guardCoversLeaks(status)") &&
      derive.includes('if (!snapshot || !snapshot.serviceRunning) return "stopped"'),
    "one machine, one colour — and a stopped service stays grey",
  );
  assert.ok(i18n.includes('"bento.head.guarded": "安全接管中 · 公网 IPv6 已临时屏蔽"'));
  assert.ok(i18n.includes('"bento.desc.guarded": "接管期间临时屏蔽公网 IPv6（本机回环、局域网和各类 VPN 内网都不受影响），你一退出就自动恢复。"'));
  // Red line: no machine, no site, no product name may be baked into the guard's production half. The test
  // half names them on purpose (it proves their absence), so the split happens at `#[cfg(test)]`.
  const guardProduction = guard.split("#[cfg(test)]")[0];
  for (const banned of ["fd7a", "2409", "198.18", "SpeedLink", "xray", "11808", "Meta"]) {
    assert.ok(!guardProduction.includes(banned), `${banned} must not be baked into the guard`);
  }
  assert.ok(guard.includes("pub fn public_v6_present()") && supervisor.includes('("reason", "no-public-v6")'), "a v4-only host is skipped");

  // The AA fix the v6.0.3 receipt promised: the advice-card chips are darker ink in the light theme.
  const css = readFileSync(new URL("../styles/atlas.css", import.meta.url), "utf8");
  assert.ok(css.includes(".atlas-advice .btn-ghost.danger") && css.includes("#a8201a"), "the 去修 chip passes AA in daylight");
});

test("v6.1.4: a private/link-local DNS bypass guard is named, symmetric and carries no machine constants", () => {
  const guard = rust("crates/le-core/src/win/dns_guard.rs");
  assert.ok(guard.includes('pub const RULE_NAME: &str = "LocalEgress-Block-DNS-Temp"'));
  assert.ok(guard.includes('pub const RULE_NAME_TCP: &str = "LocalEgress-Block-DNS-Temp-TCP"'));
  assert.ok(guard.includes("pub fn is_active("), "both protocol entries can be checked without touching them");
  assert.ok(guard.includes('pub const DNS_PORT: &str = "53"'));
  for (const range of ["10.0.0.0/8", "172.16.0.0/12", "192.168.0.0/16", "169.254.0.0/16", "fc00::/7", "fe80::/10"]) {
    assert.ok(guard.includes(`"${range}"`), `${range} is in the generic bypass scope`);
  }
  assert.ok(guard.includes("NET_FW_IP_PROTOCOL_UDP") && guard.includes("NET_FW_IP_PROTOCOL_TCP"));
  assert.ok(guard.includes("NET_FW_RULE_DIR_OUT") && guard.includes("NET_FW_ACTION_BLOCK"));
  assert.ok(guard.includes("CALL_BUDGET") && guard.includes("from_secs(5)"), "the same 5 s firewall budget");
  assert.ok(guard.includes("fn the_shipped_guard_carries_no_machine_specific_value"), "include_str! red-line test");
  const production = guard.split("#[cfg(test)]")[0];
  for (const banned of ["192.168.1.1", "192.168.1.44", "以太", "Ethernet", "ifIndex", "2409", "SpeedLink", "xray", "mihomo", "11808"]) {
    assert.ok(!production.includes(banned), `${banned} must not be baked into the DNS guard`);
  }

  const supervisor = rust("crates/le-service/src/supervisor.rs");
  assert.ok(supervisor.includes("fn guard_dns_bypass(") && supervisor.includes("fn restore_dns_bypass("));
  assert.ok(supervisor.includes("self.guard_dns_bypass(status, logs, by)"), "installed on takeover enter");
  assert.equal(
    (supervisor.match(/self\.restore_dns_bypass\(/g) ?? []).length,
    4,
    "release, rollback, stop and the boot sweep all clear it",
  );
  assert.ok(supervisor.includes('"dns-guard"') && supervisor.includes('("action", "clear")'));

  const takeover = rust("crates/le-core/src/takeover.rs");
  assert.ok(takeover.includes("pub dns_guard: String"));
});

test("v6.1.4: public route probes recognise split TUN routes and degrade the hero, orb and badge together", () => {
  const route = rust("crates/le-core/src/win/route.rs");
  assert.ok(route.includes("pub const PUBLIC_EGRESS_PROBES"));
  assert.ok(route.includes("1, 1, 1, 1") && route.includes("8, 8, 8, 8"));
  assert.ok(route.includes("pub fn best_route_to(") && route.includes("GetBestRoute2("));
  assert.ok(route.includes("pub fn public_egress_probes()") && route.includes("pub fn unanimous_public_route("));
  const live = rust("crates/le-service/src/live.rs");
  assert.ok(live.includes("route::public_egress_probes()") && live.includes("route::unanimous_public_route("));
  assert.ok(!live.includes("route::internet_routes()"), "the old /0-/1 table walk no longer decides the owner");

  const base = {
    takeover: { phase: "taken-over", verify: "ok", ipv6Guard: "blocked" },
    live: {
      ok: true,
      adapterName: "LocalEgress-TUN",
      adapterIfIndex: 54,
      defaultRouteOwner: "LocalEgress-TUN (ifIndex 54) · our tunnel",
      verifyResult: "ok",
      updatedAt: "2026-01-01 16:09:18",
    },
    audit: { state: "passed", expired: false, last: { tier: "passed-with-untested" } },
  } as never as StatusSnapshot;
  const degraded = {
    ...base,
    live: { ...base.live, defaultRouteOwner: "Ethernet (ifIndex 9) · not our tunnel" },
  } as never as StatusSnapshot;

  assert.equal(takeoverEvidenceDegraded(base), false);
  assert.equal(takeoverEvidenceDegraded(degraded), true);
  assert.equal(takeoverEvidenceDegraded({ ...base, takeover: { ...base.takeover, phase: "standby" } } as never), false);
  assert.equal(titleOrbTone(snapshotDto({ serviceRunning: true, status: base })), "safe");
  assert.equal(titleOrbTone(snapshotDto({ serviceRunning: true, status: degraded })), "warn");
  assert.equal(titleOrbTone(snapshotDto({ serviceRunning: false, status: degraded })), "stopped");

  const overview = readFileSync(new URL("../views/StatusOverview.tsx", import.meta.url), "utf8");
  assert.ok(overview.includes("takeoverEvidenceDegraded(status)"));
  assert.ok(overview.includes('t("bento.head.evidence")') && overview.includes('t("bento.kicker.evidence")'));
  assert.ok(overview.includes('t("bento.desc.evidence")'));
  assert.ok(overview.includes('t("bento.badge.unverified")'), "the Exclusive badge degrades to Unverified");
  assert.ok(overview.includes('headTone: "ok" | "warn" | "bad" | "idle"'));
  assert.ok(overview.includes(": evidenceDegraded") && overview.includes('? "warn"'), "evidence degradation sets the hero to warn");
  const orb = readFileSync(new URL("../components/FluidOrb.tsx", import.meta.url), "utf8");
  const css = readFileSync(new URL("../styles/atlas.css", import.meta.url), "utf8");
  const i18n = readFileSync(new URL("./i18n.tsx", import.meta.url), "utf8");
  assert.ok(orb.includes('"warn"') && css.includes('data-tone="warn"') && css.includes("--orb-warn-a"));
  assert.ok(i18n.includes('"bento.head.evidence": "已接管，但证据链未对齐"'));
  assert.ok(i18n.includes('"bento.badge.unverified": "待核实"'));
  assert.ok(i18n.includes('"bento.head.evidence": "Taken over, but the evidence chain disagrees"'));
});
