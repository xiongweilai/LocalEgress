import { test } from "node:test";
import assert from "node:assert/strict";
import {
  compatTestDomain,
  compatDomainList,
  parseCompatDomains,
  filterCustomCompatDomains,
  normalizeCompatDomain,
  BUILTIN_AGENT_COMPAT_DOMAINS,
  egressPath,
  isFakeIpv4,
  serviceIsRunning,
  shouldSeedDraft,
  validateCompatDomains,
  saveClearsDirty,
  capsuleState,
} from "./derive.ts";
import type { ConfigDto, StatusSnapshot } from "./ipc";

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

test("compatTestDomain verifies the user's first custom domain, else claude.ai", () => {
  assert.equal(compatTestDomain(["+.deepseek.com"]), "deepseek.com");
  assert.equal(compatTestDomain(["+.claude.ai", "*.my-agent.example.com"]), "my-agent.example.com");
  assert.equal(compatTestDomain(["+.claude.ai"]), "claude.ai");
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

test("shouldSeedDraft keeps the local draft while unsaved edits are dirty", () => {
  // A polled snapshot must not clobber an in-progress edit: dirty draft blocks the seed.
  assert.ok(!shouldSeedDraft(configuredUpstream, true));
  // First load / after discard / after save: a present config may re-seed.
  assert.ok(shouldSeedDraft(configuredUpstream, false));
  // No snapshot yet: never seed.
  assert.ok(!shouldSeedDraft(noConfig, false));
  assert.ok(!shouldSeedDraft(noConfig, true));
});

test("normalizeCompatDomain rejects malformed hosts instead of persisting them", () => {
  for (const bad of [
    "claude..ai",
    "foo_bar.com",
    "claude.ai?x=1",
    "claude.ai#frag",
    "+.co.uk",
    "co.uk",
    "1.2.3.4",
    "-bad.com",
    "bad-.com",
    ".claude.ai",
    "claude.ai-",
    "claude.123",
    "*.claude..ai",
    "claude.ai:abc:def".replace(":abc:def", "?"),
  ]) {
    assert.equal(normalizeCompatDomain(bad), null, bad);
  }
  assert.equal(normalizeCompatDomain("https://claude.ai/path?q=1"), "+.claude.ai");
  assert.equal(normalizeCompatDomain("sub.deepseek.com."), "+.sub.deepseek.com");
});

test("validateCompatDomains names the rejected pieces", () => {
  const out = validateCompatDomains("deepseek.com, claude..ai\nfoo_bar.com openai.com");
  assert.deepEqual(out.valid, ["+.deepseek.com", "+.openai.com"]);
  assert.deepEqual(out.invalid, ["claude..ai", "foo_bar.com"]);
});

test("saveClearsDirty only when no edit arrived during the save", () => {
  assert.ok(saveClearsDirty(3, 3));
  assert.ok(!saveClearsDirty(3, 4));
});

test("capsuleState: service down outranks paused, gold only when healthy", () => {
  const base = { present: true, service: "running", controllerUp: true, paused: false, healthy: true };
  assert.equal(capsuleState(base), "connected");
  assert.equal(capsuleState({ ...base, paused: true }), "paused");
  assert.equal(capsuleState({ ...base, paused: true, service: "stopped" }), "idle");
  assert.equal(capsuleState({ ...base, paused: true, controllerUp: false }), "idle");
  assert.equal(capsuleState({ ...base, present: false }), "idle");
  assert.equal(capsuleState({ ...base, healthy: false }), "idle");
});
