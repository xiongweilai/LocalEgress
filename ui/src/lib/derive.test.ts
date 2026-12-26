import { test } from "node:test";
import assert from "node:assert/strict";
import { compatTestDomain, egressPath, isFakeIpv4, serviceIsRunning, shouldSeedDraft } from "./derive.ts";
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

test("compatTestDomain strips wildcards, scheme and port and falls back to claude.ai", () => {
  assert.equal(compatTestDomain(["+.claude.ai"]), "claude.ai");
  assert.equal(compatTestDomain(["*.anthropic.com", "+.openai.com"]), "anthropic.com");
  assert.equal(compatTestDomain(["https://chatgpt.com/", "localhost:8080"]), "chatgpt.com");
  assert.equal(compatTestDomain(["  ", ""]), "claude.ai");
  assert.equal(compatTestDomain(undefined), "claude.ai");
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
