//! The upstream audit — seven probes, three verdicts per probe, one tier per report.
//!
//! This module is the **contract** half of the milestone "雷霆检查": the enums, the verdict rules, the
//! five-state machine and the exact log line format. Nothing here opens a socket; the service owns the
//! measurements (`le-service::audit_runner`) and hands its readings to these pure functions, so every rule
//! below is testable on a machine that is never touched.
//!
//! Three rules come straight from the spec and are enforced here rather than trusted to callers:
//!
//! 1. **A probe that could not run is `untested`, never `pass`.** The 2.2.14 verifier skipped silently and
//!    the field report called it a pass; the same shape of bug is impossible if `Untested` is its own value.
//! 2. **No local IPv6 address + no echo is not proof of anything**: `pass` only when the machine has no
//!    public IPv6 at all, `untested` when it has one and no source saw it ("测出是实证,测不出只是没探到").
//! 3. **Gold only for seven passes.** `AuditTier::Passed` requires every probe to be `pass`; one `untested`
//!    demotes the tier to `PassedWithUntested`, one `leak` to `LeakFound`.

use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};

use serde::{Deserialize, Serialize};

/// How many probes a complete check runs. The progress line ("3/7") and the tier rule both use it.
pub const PROBE_COUNT: usize = 7;

/// Conservative defaults (spec §5 U1/U2/U8). The service reads them from `config/localegress.json`.
pub const DEFAULT_WAIT_SECONDS: u64 = 120;
pub const DEFAULT_PROBE_TIMEOUT_MS: u64 = 8_000;
pub const DEFAULT_PROBE_RETRY: u32 = 1;
pub const DEFAULT_DEBOUNCE_SECONDS: u64 = 30;
pub const DEFAULT_RESULT_MAX_AGE_SECONDS: u64 = 1_800;

/// mihomo's fake-ip pool. An AI/agent domain answered from `198.18.0.0/15` is the agent-compat problem.
pub const FAKE_IP_FIRST: u8 = 198;
pub const FAKE_IP_SECOND: [u8; 2] = [18, 19];

// ---------------------------------------------------------------------------
// probes and verdicts
// ---------------------------------------------------------------------------

/// The seven faces of the upstream exit, in the order the check table shows them.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ProbeId {
    P1,
    P2,
    P3,
    P4,
    P5,
    P6,
    P7,
}

impl ProbeId {
    pub const ALL: [ProbeId; PROBE_COUNT] =
        [ProbeId::P1, ProbeId::P2, ProbeId::P3, ProbeId::P4, ProbeId::P5, ProbeId::P6, ProbeId::P7];

    /// `p1` … `p7`, the token in every log line and in `status.json`.
    pub fn id(&self) -> &'static str {
        match self {
            ProbeId::P1 => "p1",
            ProbeId::P2 => "p2",
            ProbeId::P3 => "p3",
            ProbeId::P4 => "p4",
            ProbeId::P5 => "p5",
            ProbeId::P6 => "p6",
            ProbeId::P7 => "p7",
        }
    }

    /// A stable English label; the window owns the localized wording.
    pub fn label(&self) -> &'static str {
        match self {
            ProbeId::P1 => "exit-ipv4",
            ProbeId::P2 => "ipv6-leak",
            ProbeId::P3 => "dns-owner",
            ProbeId::P4 => "site-region",
            ProbeId::P5 => "webrtc",
            ProbeId::P6 => "system-proxy",
            ProbeId::P7 => "fake-ip",
        }
    }

    /// A sentinel can only ever prove a leak. P3 is the one (U9, decided 2026-12-29): it looks for a public
    /// Chinese resolver in the adapter's list and nothing else, so on a clean machine `untested` is its
    /// expected answer — a tripwire that is silent, not a measurement that failed.
    pub fn is_sentinel(&self) -> bool {
        matches!(self, ProbeId::P3)
    }
}

/// The three-valued result (spec P0.1). There is deliberately no `bool` anywhere in the report.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Verdict {
    Pass,
    Leak,
    Untested,
}

impl Verdict {
    pub fn as_str(&self) -> &'static str {
        match self {
            Verdict::Pass => "pass",
            Verdict::Leak => "leak",
            Verdict::Untested => "untested",
        }
    }
}

/// One probe's outcome: the verdict, the key readings (`k=v;k=v`), the machine reason word, timing and the
/// traffic path the request actually took.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct ProbeResult {
    pub probe: ProbeId,
    pub verdict: Verdict,
    /// Key readings, no spaces (they are one token in the log). Never a secret (spec P0.3).
    pub evidence: String,
    /// A short machine word: `inconsistent`, `no-local-ipv6`, `dead-loopback`, `compat-off`, …
    pub reason: String,
    pub millis: u64,
    /// Where the request went: `upstream-socks5`, `upstream-http`, `direct`, `system`, `none`.
    pub path: String,
}

impl Default for ProbeResult {
    fn default() -> Self {
        Self {
            probe: ProbeId::P1,
            verdict: Verdict::Untested,
            evidence: String::new(),
            reason: "not-run".to_string(),
            millis: 0,
            path: "none".to_string(),
        }
    }
}

impl ProbeResult {
    pub fn pass(probe: ProbeId, evidence: impl Into<String>, millis: u64, path: impl Into<String>) -> Self {
        Self { probe, verdict: Verdict::Pass, evidence: tidy(evidence.into()), reason: String::new(), millis, path: path.into() }
    }

    pub fn leak(
        probe: ProbeId,
        reason: impl Into<String>,
        evidence: impl Into<String>,
        millis: u64,
        path: impl Into<String>,
    ) -> Self {
        Self {
            probe,
            verdict: Verdict::Leak,
            evidence: tidy(evidence.into()),
            reason: reason.into(),
            millis,
            path: path.into(),
        }
    }

    pub fn untested(
        probe: ProbeId,
        reason: impl Into<String>,
        evidence: impl Into<String>,
        millis: u64,
        path: impl Into<String>,
    ) -> Self {
        Self {
            probe,
            verdict: Verdict::Untested,
            evidence: tidy(evidence.into()),
            reason: reason.into(),
            millis,
            path: path.into(),
        }
    }

    /// The evidence with the reason appended (`evidence=…;reason=…`), which is what the check table shows.
    pub fn evidence_with_reason(&self) -> String {
        if self.reason.is_empty() {
            return self.evidence.clone();
        }
        if self.evidence.is_empty() {
            return format!("reason={}", tidy(self.reason.clone()));
        }
        format!("{};reason={}", self.evidence, tidy(self.reason.clone()))
    }

    /// `audit-probe id=<n> probe=<p1..p7> verdict=<pass|leak|untested> evidence=<…> ms=<n> path=<…>` (spec L8).
    pub fn log_line(&self, audit_id: u64) -> String {
        format!(
            "audit-probe id={audit_id} probe={} verdict={} evidence={} ms={} path={}",
            self.probe.id(),
            self.verdict.as_str(),
            if self.evidence.is_empty() { "none".to_string() } else { self.evidence_with_reason() },
            self.millis,
            if self.path.is_empty() { "none" } else { &self.path }
        )
    }
}

/// The log format is `key=value key=value …`; an evidence string with a space would end the token early.
fn tidy(value: String) -> String {
    value.replace([' ', '\r', '\n'], "_")
}

// ---------------------------------------------------------------------------
// tier and state machine
// ---------------------------------------------------------------------------

/// What a whole report concludes (spec J1–J3).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum AuditTier {
    /// Seven passes. The only tier that may wear gold.
    Passed,
    /// Nothing leaked, but at least one probe could not run. Never gold; never silent about it.
    PassedWithUntested,
    /// At least one probe found a leak.
    LeakFound,
    /// The upstream never answered. Not a leak and not a pass.
    UpstreamDown,
}

impl AuditTier {
    pub fn as_str(&self) -> &'static str {
        match self {
            AuditTier::Passed => "passed",
            AuditTier::PassedWithUntested => "passed-with-untested",
            AuditTier::LeakFound => "leak-found",
            AuditTier::UpstreamDown => "upstream-down",
        }
    }

    /// One `leak` outranks any number of `untested`; an empty report is not a pass.
    ///
    /// Sentinels (P3, U9 decision 2026-12-29) are the exception on the untested side: a probe that only ever
    /// proves a leak is *expected* to answer `untested(owner-unverified)` on a clean machine, so it must not
    /// hold the tier below a pass. Its `leak` keeps full weight — the first branch above.
    pub fn from_results(results: &[ProbeResult]) -> Self {
        if results.iter().any(|r| r.verdict == Verdict::Leak) {
            return AuditTier::LeakFound;
        }
        if results
            .iter()
            .any(|r| r.verdict == Verdict::Untested && !r.probe.is_sentinel())
        {
            return AuditTier::PassedWithUntested;
        }
        if results.len() == PROBE_COUNT {
            AuditTier::Passed
        } else {
            // A short report means probes never ran; that is "not measured", not "all clear".
            AuditTier::PassedWithUntested
        }
    }
}

/// The five user-facing states (spec M1). The TUN's internal words never appear here.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum AuditState {
    Checking,
    Passed,
    LeakFound,
    Patching,
    UpstreamDown,
}

impl AuditState {
    pub fn as_str(&self) -> &'static str {
        match self {
            AuditState::Checking => "checking",
            AuditState::Passed => "passed",
            AuditState::LeakFound => "leak-found",
            AuditState::Patching => "patching",
            AuditState::UpstreamDown => "upstream-down",
        }
    }

    pub fn parse(text: &str) -> Option<Self> {
        match text.trim().to_ascii_lowercase().as_str() {
            "checking" => Some(AuditState::Checking),
            "passed" => Some(AuditState::Passed),
            "leak-found" => Some(AuditState::LeakFound),
            "patching" => Some(AuditState::Patching),
            "upstream-down" => Some(AuditState::UpstreamDown),
            _ => None,
        }
    }
}

/// Everything that can move the state machine. The supervisor never writes a state word directly; it asks
/// [`transition`] and logs an `audit-state` line with the event that caused it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AuditEvent {
    /// The upstream answered both readiness questions and probing began.
    UpstreamReady,
    /// The wait window ran out, or a running check lost its upstream.
    WaitTimedOut,
    /// Seven passes.
    AllPassed,
    /// No leak, at least one probe could not run.
    PassedWithUntested,
    LeaksFound,
    UpstreamChanged,
    UpstreamLost,
    /// A user-approved patch began.
    PatchApproved,
    /// The patch finished and the re-check cleared the leak.
    PatchFinishedOk,
    /// The patch finished and the re-check still finds it; the original state was restored.
    PatchFinishedLeak,
    /// The patch could not be undone. Still a leak, and the window must say so in red.
    PatchRollbackFailed,
    /// A manual or scheduled check began.
    CheckStarted,
}

/// The M2 table, as code. `None` means the pair is not in the table and the caller must not write it.
pub fn transition(from: AuditState, event: AuditEvent) -> Option<AuditState> {
    use AuditEvent as E;
    use AuditState as S;
    let next = match (from, event) {
        (S::Checking, E::UpstreamReady | E::CheckStarted) => Some(S::Checking),
        (S::Checking, E::WaitTimedOut | E::UpstreamLost) => Some(S::UpstreamDown),
        (S::Checking, E::AllPassed | E::PassedWithUntested) => Some(S::Passed),
        (S::Checking, E::LeaksFound) => Some(S::LeakFound),

        (S::Passed, E::UpstreamChanged | E::CheckStarted) => Some(S::Checking),
        (S::Passed, E::UpstreamLost | E::WaitTimedOut) => Some(S::UpstreamDown),
        (S::Passed, E::LeaksFound) => Some(S::LeakFound),

        (S::LeakFound, E::CheckStarted | E::UpstreamChanged | E::UpstreamReady) => Some(S::Checking),
        (S::LeakFound, E::UpstreamLost | E::WaitTimedOut) => Some(S::UpstreamDown),
        (S::LeakFound, E::PatchApproved) => Some(S::Patching),

        (S::Patching, E::PatchFinishedOk) => Some(S::Passed),
        (S::Patching, E::PatchFinishedLeak | E::PatchRollbackFailed) => Some(S::LeakFound),
        (S::Patching, E::UpstreamLost) => Some(S::UpstreamDown),

        (S::UpstreamDown, E::UpstreamReady) => Some(S::Checking),
        (S::UpstreamDown, E::CheckStarted) => Some(S::Checking),
        (S::UpstreamDown, E::WaitTimedOut) => Some(S::UpstreamDown),
        _ => None,
    };
    next
}

/// A single whole-check report (spec L8's `audit-done` line carries the same four facts).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct AuditReport {
    pub id: u64,
    /// `service-start` | `upstream-change` | `manual` | `patch-recheck` | `expiry`.
    pub trigger: String,
    pub started_at: String,
    pub finished_at: String,
    pub tier: Option<AuditTier>,
    pub probes: Vec<ProbeResult>,
    pub exit_ip: String,
    pub exit_country: String,
    /// `source:ip/country;source:ip/country` — the P1 readings, kept verbatim for re-checking.
    pub exit_sources: String,
    pub upstream: String,
    pub message: String,
}

impl AuditReport {
    pub fn leaks(&self) -> usize {
        self.probes.iter().filter(|probe| probe.verdict == Verdict::Leak).count()
    }

    pub fn untested(&self) -> usize {
        self.probes.iter().filter(|probe| probe.verdict == Verdict::Untested).count()
    }

    pub fn probe(&self, id: ProbeId) -> Option<&ProbeResult> {
        self.probes.iter().find(|probe| probe.probe == id)
    }

    /// True when a specific probe found a leak, which is what a patch item keys on.
    pub fn leaks_at(&self, id: ProbeId) -> bool {
        self.probe(id).map(|probe| probe.verdict == Verdict::Leak).unwrap_or(false)
    }

    /// `audit-start trigger=… id=…`.
    pub fn start_line(&self) -> String {
        format!("audit-start trigger={} id={}", self.trigger, self.id)
    }

    /// `audit-done id=… tier=… leaks=… untested=…`.
    pub fn done_line(&self) -> String {
        format!(
            "audit-done id={} tier={} leaks={} untested={}",
            self.id,
            self.tier.map(|tier| tier.as_str().to_string()).unwrap_or_else(|| "none".to_string()),
            self.leaks(),
            self.untested()
        )
    }
}

/// What `status.json` carries for the audit. One object, read by the check table, the capsule and the log
/// (spec P0.5: no view may compute its own verdict from other fields).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct AuditStatus {
    /// `""` when the audit is disabled; otherwise one of the five [`AuditState`] words.
    pub state: String,
    /// `waiting-upstream` | `probing` | `idle` — the sub-state inside `checking`.
    pub phase: String,
    pub since: String,
    /// Seconds spent waiting for the upstream in the current window (spec S4).
    pub waiting_seconds: u64,
    /// True when the last report is older than the configured maximum age (spec M3).
    pub expired: bool,
    pub patch_item: String,
    pub patch_note: String,
    pub message: String,
    pub last: Option<AuditReport>,
    /// T3.2: leaks already seen with the same fingerprint, oldest first. Persisted in `data/known-leaks.json`,
    /// so "first seen" survives restarts; a leak absent from this list is a new finding.
    pub known_leaks: Vec<KnownLeak>,
    /// j4.8 (2.3.2 / I1): the strong-kill offer, its gates, and its outcome. Empty when the audit is off.
    pub kill: KillStatus,
}

impl AuditStatus {
    pub fn state_enum(&self) -> Option<AuditState> {
        AuditState::parse(&self.state)
    }

    pub fn is_active(&self) -> bool {
        !self.state.trim().is_empty()
    }

    pub fn tier(&self) -> Option<AuditTier> {
        self.last.as_ref().and_then(|report| report.tier)
    }

    pub fn leaks(&self) -> usize {
        self.last.as_ref().map(AuditReport::leaks).unwrap_or(0)
    }

    pub fn untested(&self) -> usize {
        self.last.as_ref().map(AuditReport::untested).unwrap_or(0)
    }

    /// The leaks that a patch item can address, in J4 order: `["j4.1","j4.2","j4.3","j4.4"]`.
    /// P1/P4/P5 leaks (J4.5) are told, never patched, so they are not in this list.
    pub fn patchable(&self) -> Vec<&'static str> {
        self.patchable_when(true)
    }

    /// `patchable`, narrowed by what the tunnel can carry. `carry_v6` is the core's own `ip.ipv6`: on a
    /// v4-only tunnel a P2 leak cannot be cleared by any takeover — 2.3.1 field, 07:43, started j4.1,
    /// verified, re-checked the same `p2 leak` and rolled back — so j4.1 is not listed then. The service
    /// and the window ask the same question, so neither can offer a fix that is known to roll back.
    pub fn patchable_when(&self, carry_v6: bool) -> Vec<&'static str> {
        let Some(report) = self.last.as_ref() else { return Vec::new() };
        let mut items = Vec::new();
        if report.leaks_at(ProbeId::P2) && carry_v6 {
            items.push("j4.1");
        }
        if report.leaks_at(ProbeId::P3) {
            items.push("j4.2");
        }
        if report.leaks_at(ProbeId::P6) {
            items.push("j4.3");
        }
        if report.leaks_at(ProbeId::P7) {
            items.push("j4.4");
        }
        items
    }

    /// The one reason a consented j4.1 must be refused: the leak is IPv6 and the tunnel does not carry it.
    pub fn j4_1_blocked_by_v6(&self, carry_v6: bool) -> bool {
        !carry_v6 && self.patchable_when(true).contains(&"j4.1")
    }

    /// j4.8's trigger set (K2.1): `p2`/`p5` leaks, plus `p7` when its reason is `foreign-fake-ip`, and only
    /// from this round's report.
    ///
    /// `p7|foreign-fake-ip` was added in 6.0.1 (2026-12-31 field): the machine showed "another app's fake-IP
    /// pool is answering our lookups" on the overview, yet the strong-kill card had nothing to offer — the
    /// only leak in the round was p7, which K2.1 excluded by construction. That left the operator with a red
    /// card, a "fix it" entry, and a grey button. The reason is narrow on purpose: `p7|compat-off` (our own
    /// core answering with fake IPs because the compat switch is off) is repaired by the compat patch, never
    /// by removing someone else's adapter, so it stays out of this set.
    /// `untested`, the sentinel and p1/p4/p6 stay excluded.
    pub fn kill_trigger_leaks(&self) -> Vec<String> {
        let Some(report) = self.last.as_ref() else { return Vec::new() };
        let mut leaks = Vec::new();
        if report.leaks_at(ProbeId::P2) {
            leaks.push("p2".to_string());
        }
        if report.leaks_at(ProbeId::P5) {
            leaks.push("p5".to_string());
        }
        if report.leaks_at(ProbeId::P7)
            && report
                .probe(ProbeId::P7)
                .map(|probe| probe.reason == "foreign-fake-ip")
                .unwrap_or(false)
        {
            leaks.push("p7".to_string());
        }
        leaks
    }
}

// ---------------------------------------------------------------------------
// verdict rules — the measurements arrive as plain values, so they can be tested here
// ---------------------------------------------------------------------------

/// One exit-address source's answer.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ExitSource {
    pub name: String,
    pub ip: String,
    pub country: String,
    pub asn: String,
}

/// P1: two independent sources must agree on the address and on the country.
///
/// One source is `untested` on purpose: agreement cannot be shown against itself, and calling a single
/// source "consistent" is the same silent-skip bug the spec forbids.
pub fn exit_verdict(sources: &[ExitSource]) -> Verdict {
    let answered: Vec<&ExitSource> = sources.iter().filter(|source| !source.ip.trim().is_empty()).collect();
    if answered.len() < 2 {
        return Verdict::Untested;
    }
    let first = answered[0];
    let same_ip = answered.iter().all(|source| source.ip.trim() == first.ip.trim());
    let same_country = answered
        .iter()
        .filter(|source| !source.country.trim().is_empty() && !first.country.trim().is_empty())
        .all(|source| source.country.trim().eq_ignore_ascii_case(first.country.trim()));
    if same_ip && same_country {
        Verdict::Pass
    } else {
        Verdict::Leak
    }
}

/// The default mihomo fake-ip pool in the conservative `/15` form P7 has always used.
/// `FAKE_IP_FIRST`/`FAKE_IP_SECOND` name exactly `198.18.0.0/15`.
pub const MIHOMO_FAKE_IP_CIDR: &str = "198.18.0.0/15";
/// `dns.fake-ip-range` as rendered by the mihomo config; used only to detect a config override.
pub const MIHOMO_DEFAULT_FAKE_IP_RANGE: &str = "198.18.0.1/16";

/// One core's fake-IP pool, derived from that core's own config.
///
/// P7 core-aware extension: mihomo and the fork judge their own pools. `100.99.0.0/16` lies inside
/// `100.64.0.0/10` (CGNAT), so it must never enter a generic detector — a real carrier-grade NAT
/// address on the mihomo core would then be reported as a fake-IP leak. Callers name the core via
/// [`fake_ip_pool`] or read the generated config via [`fake_ip_pool_from_core_yaml`].
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct FakeIpPool {
    /// Normalised `addr/len` strings, for the evidence line.
    pub cidrs: Vec<String>,
    v4: Vec<(u32, u8)>,
    v6: Vec<(u128, u8)>,
}

impl FakeIpPool {
    pub fn from_cidrs<I, S>(cidrs: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: AsRef<str>,
    {
        let mut pool = Self::default();
        for cidr in cidrs {
            if let Some((label, v4, v6)) = parse_cidr(cidr.as_ref()) {
                pool.cidrs.push(label);
                if let Some(network) = v4 {
                    pool.v4.push(network);
                }
                if let Some(network) = v6 {
                    pool.v6.push(network);
                }
            }
        }
        pool
    }

    pub fn is_empty(&self) -> bool {
        self.v4.is_empty() && self.v6.is_empty()
    }

    /// The pool as one evidence token (`addr/len,addr/len`).
    pub fn label(&self) -> String {
        self.cidrs.join(",")
    }

    /// True when `text` is an IPv4/IPv6 literal (optionally `addr/len`) inside this pool.
    pub fn contains(&self, text: &str) -> bool {
        let head = text.trim().split_once('/').map_or(text.trim(), |(head, _)| head.trim());
        if let Ok(addr) = head.parse::<Ipv4Addr>() {
            let bits = u32::from(addr);
            return self.v4.iter().any(|&(net, len)| (bits & v4_mask(len)) == net);
        }
        if let Ok(addr) = head.parse::<Ipv6Addr>() {
            let bits = u128::from(addr);
            return self.v6.iter().any(|&(net, len)| (bits & v6_mask(len)) == net);
        }
        false
    }
}

fn v4_mask(len: u8) -> u32 {
    if len == 0 { 0 } else { u32::MAX << (32 - len.min(32)) }
}

fn v6_mask(len: u8) -> u128 {
    if len == 0 { 0 } else { u128::MAX << (128 - len.min(128)) }
}

/// Parse `addr/len` into a normalised `(label, v4, v6)`. Invalid input is ignored rather than
/// silently widening the pool.
fn parse_cidr(text: &str) -> Option<(String, Option<(u32, u8)>, Option<(u128, u8)>)> {
    let text = text.trim().trim_matches('"').trim();
    let (head, len) = text.split_once('/')?;
    let len: u8 = len.trim().parse().ok()?;
    let head = head.trim();
    if let Ok(addr) = head.parse::<Ipv4Addr>() {
        if len > 32 {
            return None;
        }
        let net = u32::from(addr) & v4_mask(len);
        return Some((format!("{}/{}", Ipv4Addr::from(net), len), Some((net, len)), None));
    }
    if let Ok(addr) = head.parse::<Ipv6Addr>() {
        if len > 128 {
            return None;
        }
        let net = u128::from(addr) & v6_mask(len);
        return Some((format!("{}/{}", Ipv6Addr::from(net), len), None, Some((net, len))));
    }
    None
}

/// The fake-IP pool of `core`, from that core's own config.
///
/// * `Mihomo`: the conservative `198.18.0.0/15`, unless `dns.fake-ip-range` was changed — then
///   the configured CIDR is the pool. The fork's `100.99.0.0/16` is never added here.
/// * `ClashRs`: only the fork's own pools, taken from the translation layer's single source of
///   truth so the detector and the generated config cannot drift apart.
pub fn fake_ip_pool(core: crate::config::CoreKind, dns_fake_ip_range: &str) -> FakeIpPool {
    use crate::config::CoreKind;
    match core {
        CoreKind::Mihomo => {
            let configured = dns_fake_ip_range.trim();
            let pool = if configured.is_empty() || configured == MIHOMO_DEFAULT_FAKE_IP_RANGE {
                FakeIpPool::from_cidrs([MIHOMO_FAKE_IP_CIDR])
            } else {
                FakeIpPool::from_cidrs([configured])
            };
            if pool.is_empty() {
                FakeIpPool::from_cidrs([MIHOMO_FAKE_IP_CIDR])
            } else {
                pool
            }
        }
        CoreKind::ClashRs => FakeIpPool::from_cidrs([
            crate::clashrs::FORK_FAKE_IP_RANGE,
            crate::clashrs::FORK_FAKE_IP_RANGE6,
        ]),
    }
}

/// Read the fake-IP pool from the `dns:` block of the config a core actually starts with.
/// `None` means the file has no usable `fake-ip-range`, so the caller can fall back to
/// [`fake_ip_pool`] instead of inventing a pool.
pub fn fake_ip_pool_from_core_yaml(core: crate::config::CoreKind, yaml: &str) -> Option<FakeIpPool> {
    let mut in_dns = false;
    let mut ranges: Vec<String> = Vec::new();
    for raw in yaml.lines() {
        let line = raw.trim_end_matches('\r');
        let trimmed = line.trim();
        if !line.starts_with([' ', '\t', '#']) {
            in_dns = trimmed == "dns:";
            continue;
        }
        if !in_dns {
            continue;
        }
        for key in ["fake-ip-range:", "fake-ip-range6:"] {
            if let Some(value) = trimmed.strip_prefix(key) {
                ranges.push(value.trim().trim_matches('"').to_string());
            }
        }
    }
    // mihomo renders the /16 form but P7 has always watched the conservative /15. Keep that
    // reading stable when the config is at its default; an explicit override stays as written.
    if core == crate::config::CoreKind::Mihomo {
        ranges = ranges
            .into_iter()
            .map(|range| {
                if range == MIHOMO_DEFAULT_FAKE_IP_RANGE {
                    MIHOMO_FAKE_IP_CIDR.to_string()
                } else {
                    range
                }
            })
            .collect();
    }
    // G2: keep the evidence label in family order (IPv4, then IPv6) whatever order the generated
    // config declared the ranges in. Only the presentation is normalised; the pool itself is the same.
    ranges.sort_by_key(|range| range.contains(':'));
    let pool = FakeIpPool::from_cidrs(ranges);
    (!pool.is_empty()).then_some(pool)
}

/// Default mihomo pool for the legacy entry points below. Adding a second core's pool can never
/// silently widen this one.
fn mihomo_default_pool() -> FakeIpPool {
    FakeIpPool::from_cidrs([MIHOMO_FAKE_IP_CIDR])
}

/// True for an address inside the **mihomo** core's default fake-ip pool `198.18.0.0/15`.
///
/// Legacy convenience entry point for callers that do not know the core. A core-aware probe must
/// use [`FakeIpPool::contains`] with [`fake_ip_pool`] instead; notably `100.99.x.x` (CGNAT) is
/// never fake here.
pub fn is_fake_ip(text: &str) -> bool {
    mihomo_default_pool().contains(text)
}

/// One IPv6 literal, with or without a `/len` suffix (`2409:8a50:4a4:4880::/64`) and with surrounding
/// whitespace. Evidence carries the prefixed form, so every comparison has to read it the same way.
fn v6_literal(text: &str) -> Option<Ipv6Addr> {
    let text = text.trim();
    let head = text.split_once('/').map_or(text, |(head, _length)| head);
    head.trim().parse().ok()
}

/// Two IPv6 addresses in the same `/64` are the same subscriber prefix: a leaked echo of the machine's own
/// `/64` is the 2409-shaped leak the whole product exists to catch.
///
/// 2.3.1 field fix: this compared raw `parse::<Ipv6Addr>()`, and the local operand is printed as
/// `2409:8a50:4a4:4880::/64` — which never parses — so a same-`/64` echo read `pass`. The unit tests missed it
/// because they fed bare addresses, the one form the evidence line never contains.
pub fn same_prefix64(left: &str, right: &str) -> bool {
    match (v6_literal(left), v6_literal(right)) {
        (Some(a), Some(b)) => a.segments()[..4] == b.segments()[..4],
        _ => false,
    }
}

/// P2's three-way rule (spec P2 + the field evidence behind it).
///
/// * every echo source silent and no public IPv6 on this machine → `pass` (`no-local-ipv6`: nothing to leak)
/// * every echo source silent while the machine *has* a public IPv6 → `untested` (`echoed-none`): "测不出
///   只是没探到", so it must not be counted as a pass
/// * any echoed address sharing a `/64` with a local prefix → `leak`
/// * echoed addresses, none local → `pass`
pub fn ipv6_verdict(answered: bool, echoed: &[String], local_prefixes: &[String]) -> Verdict {
    if !answered {
        return Verdict::Untested;
    }
    let local_has_public = local_prefixes.iter().any(|prefix| is_public_ipv6(prefix));
    if echoed.is_empty() {
        return if local_has_public { Verdict::Untested } else { Verdict::Pass };
    }
    let leaks = local_prefixes
        .iter()
        .any(|prefix| echoed.iter().any(|echo| same_prefix64(prefix, echo)));
    if leaks {
        Verdict::Leak
    } else {
        Verdict::Pass
    }
}

/// A global-unicast IPv6 (`2000::/3`), not link-local, loopback or ULA. The `/len` form counts too: the local
/// operand is printed as a prefix.
pub fn is_public_ipv6(text: &str) -> bool {
    match v6_literal(text) {
        Some(addr) => {
            let segments = addr.segments();
            // 2000::/3 → the first three bits of the first segment are 001.
            (segments[0] & 0xE000) == 0x2000 && !addr.is_loopback()
        }
        None => false,
    }
}

/// P4: the key site's region against the P1 exit country. An empty site reading is `untested`, an empty
/// exit country is `untested` too — the comparison has no second operand and must not invent one.
pub fn site_region_verdict(site_region: &str, exit_country: &str) -> Verdict {
    if site_region.trim().is_empty() || exit_country.trim().is_empty() {
        return Verdict::Untested;
    }
    if site_region.trim().eq_ignore_ascii_case(exit_country.trim()) {
        Verdict::Pass
    } else {
        Verdict::Leak
    }
}

/// P5: any collected public address that is not the P1 exit address is an exposed second path.
pub fn webrtc_verdict(public: &[String], exit_ip: &str) -> Verdict {
    let public: Vec<&String> = public.iter().filter(|item| !item.trim().is_empty()).collect();
    if public.is_empty() {
        return Verdict::Untested;
    }
    if exit_ip.trim().is_empty() {
        return Verdict::Untested;
    }
    if public.iter().any(|item| item.trim() != exit_ip.trim()) {
        Verdict::Leak
    } else {
        Verdict::Pass
    }
}

/// P7: a fake-IP answer to an AI domain is a leak. The caller names the reason (`compat-off` when
/// the switch is off, `fake-ip-answered` when it is on but did not take effect), because those two need
/// different words in the window — see J4.4. Legacy form for the default mihomo core.
pub fn fake_ip_verdict(resolved: Option<&str>) -> Verdict {
    fake_ip_verdict_in(resolved, &mihomo_default_pool())
}

/// Core-aware form: judge `resolved` against `pool`, not against a hardcoded range.
pub fn fake_ip_verdict_in(resolved: Option<&str>, pool: &FakeIpPool) -> Verdict {
    match resolved {
        None => Verdict::Untested,
        Some(address) => {
            if pool.contains(address) {
                Verdict::Leak
            } else {
                Verdict::Pass
            }
        }
    }
}

/// P7's rule, stated over the two facts the probe actually has (T1.3, 2.3.1).
///
/// * no answer from any sampled domain → `untested` (`resolve-failed`): nothing was measured
/// * any answer inside the current core's fake-IP pool → `leak`: the agent will be handed a fake address
/// * any answer at all, none of them fake → `pass`: a real public address (IPv4 **or** IPv6) is the reading
///
/// 2.3.0 collapsed "answered with IPv6" into "did not resolve", which is the self-contradiction T1.3 names:
/// evidence showing two real addresses next to `reason=resolve-failed`.
pub fn p7_verdict(answered: bool, fake: Option<&str>) -> Verdict {
    p7_verdict_for(answered, fake, &mihomo_default_pool())
}

/// Core-aware form of [`p7_verdict`]. `fake` is the first suspect answer the probe collected; the
/// pool decides whether it really is a fake IP for the running core.
pub fn p7_verdict_for(answered: bool, fake: Option<&str>, pool: &FakeIpPool) -> Verdict {
    if !answered {
        return Verdict::Untested;
    }
    match fake {
        Some(address) if pool.contains(address) => Verdict::Leak,
        _ => Verdict::Pass,
    }
}

/// The first answer that came from **another TUN's** fake-IP pool (v5.1).
///
/// `198.18.0.0/15` is mihomo's default pool. Under the fork (pool `100.99.0.0/16`) an answer of
/// `198.18.0.13` is not ours at all — it belongs to a second Wintun tunnel (SpeedLinkTun / `Meta`) that has
/// taken the default route and the port-53 hijack. Before this, P7 asked only "is it *my* fake IP", so that
/// answer read `pass`, and the check table printed a clean table while every AI domain resolved to a dead
/// address. A foreign fake address is a leak with a different owner, and it must be named.
pub fn foreign_fake_ip(answer: Option<&str>, pool: &FakeIpPool) -> Option<String> {
    let address = answer?.trim();
    if address.is_empty() || pool.contains(address) {
        return None;
    }
    mihomo_default_pool().contains(address).then(|| address.to_string())
}

/// P7 with the foreign pool taken into account: an answer inside `198.18.0.0/15` that is not the running
/// core's own pool wins over everything else, because the leak is "another tunnel is resolving for us".
pub fn p7_verdict_for_with_foreign(
    answered: bool,
    fake: Option<&str>,
    foreign: Option<&str>,
    pool: &FakeIpPool,
) -> Verdict {
    if !answered {
        return Verdict::Untested;
    }
    // Defensive: an address inside *our* pool cannot be foreign, whoever passed it in.
    if foreign.is_some_and(|address| !address.trim().is_empty() && !pool.contains(address.trim())) {
        return Verdict::Leak;
    }
    match fake {
        Some(address) if pool.contains(address) => Verdict::Leak,
        _ => Verdict::Pass,
    }
}

/// T3.2: one leak that has been seen before. Keyed by probe **and** the evidence fingerprint, so a new variant
/// of the same leak keeps its own "first seen" while the daily repeat of yesterday's reading does not read as
/// news.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct KnownLeak {
    /// `p2` … `p7`.
    pub probe: String,
    /// `<probe>|<reason>|<evidence>`: the exact token the probe line carries.
    pub fingerprint: String,
    /// The evidence as first seen; the window matches the row on this because it is the text it displays.
    pub evidence: String,
    /// Local stamp of the report that first carried it. Persisted, so a restart does not reset it.
    pub first_seen: String,
}

impl KnownLeak {
    /// The fingerprint of one leaking probe: probe, reason and readings, verbatim.
    pub fn fingerprint_of(result: &ProbeResult) -> String {
        format!("{}|{}|{}", result.probe.id(), result.reason, result.evidence)
    }

    pub fn of(result: &ProbeResult, first_seen: &str) -> Self {
        Self {
            probe: result.probe.id().to_string(),
            fingerprint: Self::fingerprint_of(result),
            evidence: result.evidence.clone(),
            first_seen: first_seen.to_string(),
        }
    }
}

/// j4.8 (2.3.2 final, third-round rectification 2026-12-29): one TUN device the service looked at while
/// deciding whether to offer a strong-kill.
///
/// The classification is deliberately three-valued: `own` goes through the existing heal, `foreign` may be
/// offered for removal **after the operator nods**, and `unknown` is told but never offered. A shared friendly
/// name (`Meta`) is not evidence on its own — field, 2.3.1: our own TUN and another product's carry the same
/// name, so name alone would point the removal at our own tunnel.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct KillCandidate {
    /// The PnP instance id (`SWD\WINTUN\{…}`) — the thing that is actually removed.
    pub instance_id: String,
    pub friendly_name: String,
    /// `own` | `foreign` | `unknown`.
    pub class: String,
    /// Which independent evidence spoke, comma-joined (`name-not-ours`, `foreign-holder`, `route-holds-default`,
    /// `desc-other-product`, `own-core-running`, `stale-node`). Kept verbatim in the log line and shown to the
    /// operator.
    pub evidence: String,
    /// The PnP status word the device table carried (`OK`, `Unknown`, …). Shown with the device so a residual node
    /// is not mistaken for a live tunnel.
    pub status: String,
    /// The adapter's `ifIndex`; 0 when the PnP node has no adapter in the IP stack at all.
    pub if_index: u32,
    /// True when this device's adapter carries `0.0.0.0/0`. Only such a device can be the leak's path, and only
    /// such a device is ever offered.
    pub carries_default: bool,
    /// True when the node has no adapter (a residual left behind by a closed product). Such a node can never be
    /// `foreign` on its own, is never offered, and the card spells it out.
    pub stale: bool,
}

/// j4.8's state for `status.json`. The window renders this and nothing else (spec K7.3: one source of truth).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct KillStatus {
    /// How the offer stands to the operator: `""` (nothing to say), `offered`, `skipped`, `executing`,
    /// `done`. The skip reason is in [`KillStatus::skip_reason`].
    pub state: String,
    pub since: String,
    /// The device an approval would remove; empty unless `state=offered`.
    pub device: String,
    pub device_name: String,
    pub device_class: String,
    /// The evidence sentence for the offered device (K1.2: at least two independent classes had to agree).
    pub evidence: String,
    /// `p2` | `p5` | `p2+p5` — the leaks that actually triggered the offer (K2.1).
    pub trigger: String,
    /// The probes' own evidence for the trigger, so the card quotes measurements rather than adjectives.
    pub trigger_evidence: String,
    /// The core's `ip.ipv6` at the time of the offer: on a v4-only tunnel the card must say p2 will survive
    /// the kill (K2.3), and the operator decides with that sentence in front of them.
    pub carry_v6: bool,
    /// `no-leak` | `no-foreign-device` | `foreign-no-default-route` | `upstream-down` | `patching` | `cooling` |
    /// `capped` | `silenced` | `restored`.
    pub skip_reason: String,
    pub applied_this_hour: u32,
    pub limit_this_hour: u32,
    /// `ok` | `rolled-back` | `rollback-failed` | `kill-failed` | `refused`.
    pub result: String,
    pub result_note: String,
    /// `p2:pass,p5:leak,p7:untested` — the re-check read back per item (K4.5), never one word for all.
    pub recheck: String,
    /// True while the restore entry must be reachable (K5.2): the restore button is shown from execution on,
    /// whether the kill succeeded or failed.
    pub restore: bool,
    pub candidates: Vec<KillCandidate>,
}

/// How the offer stands after the gates (K2.1/K2.2/K6). Pure so every branch is testable without a machine.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum KillDecision {
    Offer,
    /// The gate that stopped it — the exact word the log line and the card carry.
    Skip(&'static str),
}

/// The inputs of the j4.8 gate, as the service observes them.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct KillGate {
    /// The probes that leaked this round, narrowed to the two that may trigger a kill (`p2`, `p5`).
    pub trigger_leaks: Vec<String>,
    /// How many TUN devices the classification called `foreign` **and** that carry the default route — the only
    /// ones whose removal can cut the leak path.
    pub foreign_devices: usize,
    /// Foreign devices exist but none of them carries the default route: a kill would remove something without
    /// stopping the leak, so it is not offered.
    pub foreign_off_path: usize,
    pub upstream_up: bool,
    pub patching: bool,
    /// A strong-kill ran inside the cooldown window (K6.3).
    pub cooling: bool,
    /// The per-device hourly cap is spent (K6.2).
    pub capped: bool,
    /// The operator said no to this device + leak fingerprint in this session (K3.3).
    pub silenced: bool,
}

/// Decide whether j4.8 may be offered. Order matters for the sentence the operator reads:
///
/// * no trigger leak → nothing to kill for (K2.2: `untested`, the sentinel, and p1/p4/p6 never trigger; p7
///   only when its reason is `foreign-fake-ip`, never `compat-off`);
/// * no foreign device → nothing to remove (K1.5: tell the leak, offer the existing patch items);
/// * upstream down → recover the upstream first, a kill cannot fix a vanished upstream (K2.1.4);
/// * already patching → one thing at a time (M5);
/// * the operator's own "no" beats every timer (K3.3), then the cooldown, then the hourly cap.
pub fn kill_decision(gate: &KillGate) -> KillDecision {
    if gate.trigger_leaks.is_empty() {
        return KillDecision::Skip("no-leak");
    }
    // A refusal or a spent cap is about a device that *does* exist: the operator must still be told why that
    // device is not being offered (the 重新申请 entry lives on that state), so those two pass this door.
    if gate.foreign_devices == 0 && !gate.silenced && !gate.capped {
        if gate.foreign_off_path > 0 {
            return KillDecision::Skip("foreign-no-default-route");
        }
        return KillDecision::Skip("no-foreign-device");
    }
    if !gate.upstream_up {
        return KillDecision::Skip("upstream-down");
    }
    if gate.patching {
        return KillDecision::Skip("patching");
    }
    if gate.silenced {
        return KillDecision::Skip("silenced");
    }
    if gate.cooling {
        return KillDecision::Skip("cooling");
    }
    if gate.capped {
        return KillDecision::Skip("capped");
    }
    KillDecision::Offer
}

/// The trigger phrase for a set of leaking probes, in the order the card reads them.
///
/// 6.0.1: `p7` joined the set because `p7|foreign-fake-ip` now opens the gate on its own; without it the card
/// would say "trigger: " and name nothing after a foreign fake-IP pool walked it into the offer.
pub fn kill_trigger_word(leaks: &[String]) -> String {
    let mut parts = Vec::new();
    for probe in ["p2", "p5", "p7"] {
        if leaks.iter().any(|leak| leak == probe) {
            parts.push(probe);
        }
    }
    parts.join("+")
}

/// Which device the offer may name, out of everything the classification saw.
///
/// Only a `foreign` device that carries `0.0.0.0/0` can be the leak's path: removing a device the traffic never
/// crosses would disconnect somebody else's VPN and leave the leak exactly where it was.
pub fn kill_offer_target(candidates: &[KillCandidate]) -> Option<&KillCandidate> {
    candidates
        .iter()
        .filter(|candidate| candidate.class == "foreign" && candidate.carries_default)
        .max_by_key(|candidate| evidence_strength(&candidate.evidence))
}

/// How much a comma-joined evidence list says: a named holder first, then the number of independent classes.
fn evidence_strength(evidence: &str) -> usize {
    let classes = evidence.split(',').filter(|token| !token.trim().is_empty()).count();
    let holder = evidence.split(',').any(|token| token.trim() == "foreign-holder");
    usize::from(holder) * 100 + classes
}

/// P6: a loopback proxy pointing at a dead port is the only leak this probe can prove. A corporate upstream
/// (non-loopback) is not ours to judge and is `untested`; a disabled proxy with a stale string is harmless.
pub fn system_proxy_verdict(enable: i64, server: &str, loopback_alive: Option<bool>) -> Verdict {
    if enable == 0 {
        return Verdict::Pass;
    }
    let server = server.trim();
    if server.is_empty() {
        return Verdict::Pass;
    }
    match loopback_endpoint(server) {
        Some(_) => match loopback_alive {
            Some(true) => Verdict::Pass,
            Some(false) => Verdict::Leak,
            None => Verdict::Untested,
        },
        None => Verdict::Untested,
    }
}

/// `127.0.0.1:11808` / `http=127.0.0.1:8080;https=…` → the first loopback `host:port`, else `None`.
pub fn loopback_endpoint(server: &str) -> Option<String> {
    for entry in server.split([';', ' ']) {
        let entry = entry.trim();
        let entry = entry.split('=').last().unwrap_or(entry);
        let entry = entry.trim();
        let (host, port) = entry.rsplit_once(':')?;
        let host = host.trim().trim_start_matches('[').trim_end_matches(']');
        let loopback = host == "localhost"
            || host == "::1"
            || host.parse::<Ipv4Addr>().map(|addr| addr.is_loopback()).unwrap_or(false);
        if loopback && !port.trim().is_empty() {
            return Some(entry.to_string());
        }
    }
    None
}

/// `1.2.3.4` from an arbitrary echo body (bare address, JSON or prose). Kept here so the service's probes and
/// the unit tests agree on what a reading is.
pub fn first_ip(text: &str) -> Option<IpAddr> {
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return None;
    }
    let mut token = String::new();
    for ch in trimmed.chars() {
        if ch.is_ascii_hexdigit() || ch == '.' || ch == ':' {
            token.push(ch);
        } else if !token.is_empty() {
            if let Ok(addr) = token.parse::<IpAddr>() {
                return Some(addr);
            }
            token.clear();
        }
    }
    token.parse::<IpAddr>().ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pass(id: ProbeId) -> ProbeResult {
        ProbeResult::pass(id, "ok", 12, "upstream-socks5")
    }

    fn leak(id: ProbeId) -> ProbeResult {
        ProbeResult::leak(id, "inconsistent", "sources=a/b;c/d", 20, "upstream-socks5")
    }

    fn untested(id: ProbeId) -> ProbeResult {
        ProbeResult::untested(id, "timeout", "", 8_000, "none")
    }

    // -- tier ----------------------------------------------------------------

    #[test]
    fn seven_passes_is_the_only_gold_tier() {
        let all: Vec<ProbeResult> = ProbeId::ALL.iter().map(|id| pass(*id)).collect();
        assert_eq!(AuditTier::from_results(&all), AuditTier::Passed);
    }

    #[test]
    fn one_untested_demotes_and_one_leak_outranks_untested() {
        // P3 is a sentinel (U9): its untested is the expected reading and does not demote the tier.
        let mut results: Vec<ProbeResult> = ProbeId::ALL.iter().map(|id| pass(*id)).collect();
        results[2] = untested(ProbeId::P3);
        assert_eq!(AuditTier::from_results(&results), AuditTier::Passed);

        // Any other probe's untested still demotes: that is "we could not measure this", not a silent pass.
        results[0] = untested(ProbeId::P1);
        assert_eq!(AuditTier::from_results(&results), AuditTier::PassedWithUntested);

        results[0] = pass(ProbeId::P1);
        results[1] = leak(ProbeId::P2);
        assert_eq!(AuditTier::from_results(&results), AuditTier::LeakFound);
    }

    #[test]
    fn a_sentinel_leak_keeps_full_weight() {
        // R1.2: excluding the sentinel from the untested count must not weaken its leak.
        let mut results: Vec<ProbeResult> = ProbeId::ALL.iter().map(|id| pass(*id)).collect();
        results[2] = leak(ProbeId::P3);
        assert_eq!(AuditTier::from_results(&results), AuditTier::LeakFound);

        // Six pass + a sentinel sentinel-untested is a gold tier, but only when all seven rows are there.
        let mut gold: Vec<ProbeResult> = ProbeId::ALL.iter().map(|id| pass(*id)).collect();
        gold[2] = untested(ProbeId::P3);
        assert_eq!(AuditTier::from_results(&gold), AuditTier::Passed);
        assert!(gold.iter().any(|r| r.probe.is_sentinel()));
        // A report that is missing a probe is still short, even when the missing one is the sentinel.
        let short: Vec<ProbeResult> = gold.iter().filter(|r| r.probe != ProbeId::P3).cloned().collect();
        assert_eq!(AuditTier::from_results(&short), AuditTier::PassedWithUntested);
    }

    #[test]
    fn a_short_report_is_not_a_pass() {
        let partial: Vec<ProbeResult> = ProbeId::ALL[..5].iter().map(|id| pass(*id)).collect();
        assert_eq!(AuditTier::from_results(&partial), AuditTier::PassedWithUntested);
        assert_eq!(AuditTier::from_results(&[]), AuditTier::PassedWithUntested);
    }

    // -- state machine -------------------------------------------------------

    #[test]
    fn the_m2_rows_hold() {
        use AuditEvent as E;
        use AuditState as S;
        let rows = [
            (S::Checking, E::UpstreamReady, S::Checking),
            (S::Checking, E::WaitTimedOut, S::UpstreamDown),
            (S::Checking, E::AllPassed, S::Passed),
            (S::Checking, E::PassedWithUntested, S::Passed),
            (S::Checking, E::LeaksFound, S::LeakFound),
            (S::Checking, E::UpstreamLost, S::UpstreamDown),
            (S::LeakFound, E::PatchApproved, S::Patching),
            (S::Patching, E::PatchFinishedOk, S::Passed),
            (S::Patching, E::PatchFinishedLeak, S::LeakFound),
            (S::Patching, E::PatchRollbackFailed, S::LeakFound),
            (S::Passed, E::UpstreamChanged, S::Checking),
            (S::Passed, E::UpstreamLost, S::UpstreamDown),
            (S::LeakFound, E::UpstreamChanged, S::Checking),
            (S::UpstreamDown, E::UpstreamReady, S::Checking),
            (S::Patching, E::UpstreamLost, S::UpstreamDown),
        ];
        for (from, event, to) in rows {
            assert_eq!(transition(from, event), Some(to), "{from:?} + {event:?}");
        }
    }

    #[test]
    fn illegal_moves_are_rejected_instead_of_silently_written() {
        use AuditEvent as E;
        use AuditState as S;
        assert_eq!(transition(S::Passed, E::PatchApproved), None);
        assert_eq!(transition(S::UpstreamDown, E::AllPassed), None);
        assert_eq!(transition(S::Patching, E::UpstreamChanged), None);
        assert_eq!(transition(S::Checking, E::PatchApproved), None);
    }

    // -- log lines -----------------------------------------------------------

    #[test]
    fn the_probe_log_line_has_the_contract_shape() {
        let result = ProbeResult::leak(ProbeId::P2, "local-ipv6", "ipv6=2409:8a00::1;local=2409:8a00::/64", 851, "upstream-socks5");
        assert_eq!(
            result.log_line(7),
            "audit-probe id=7 probe=p2 verdict=leak evidence=ipv6=2409:8a00::1;local=2409:8a00::/64;reason=local-ipv6 ms=851 path=upstream-socks5"
        );
    }

    #[test]
    fn evidence_never_carries_a_space_into_the_line() {
        let result = ProbeResult::untested(ProbeId::P3, "no resolver answered", "resolvers=114.114.114.114 223.5.5.5", 900, "system");
        let line = result.log_line(1);
        assert!(!line[line.find("evidence=").unwrap()..line.find(" ms=").unwrap()].contains(' '), "{line}");
        assert!(line.contains("resolvers=114.114.114.114_223.5.5.5"), "{line}");
        assert!(line.contains("reason=no_resolver_answered"), "{line}");
    }

    #[test]
    fn start_and_done_lines_name_the_four_facts() {
        let mut report = AuditReport { id: 3, trigger: "manual".to_string(), ..Default::default() };
        report.probes = Vec::new();
        assert_eq!(report.start_line(), "audit-start trigger=manual id=3");
        assert_eq!(report.done_line(), "audit-done id=3 tier=none leaks=0 untested=0");

        report.probes = vec![pass(ProbeId::P1), leak(ProbeId::P2), untested(ProbeId::P3)];
        report.tier = Some(AuditTier::LeakFound);
        assert_eq!(report.done_line(), "audit-done id=3 tier=leak-found leaks=1 untested=1");
    }

    // -- P1 ------------------------------------------------------------------

    fn source(name: &str, ip: &str, country: &str) -> ExitSource {
        ExitSource { name: name.to_string(), ip: ip.to_string(), country: country.to_string(), asn: String::new() }
    }

    #[test]
    fn two_sources_must_agree_on_both_address_and_country() {
        assert_eq!(
            exit_verdict(&[source("a", "1.2.3.4", "SG"), source("b", "1.2.3.4", "sg")]),
            Verdict::Pass
        );
        assert_eq!(
            exit_verdict(&[source("a", "1.2.3.4", "SG"), source("b", "5.6.7.8", "SG")]),
            Verdict::Leak
        );
        assert_eq!(
            exit_verdict(&[source("a", "1.2.3.4", "SG"), source("b", "1.2.3.4", "HK")]),
            Verdict::Leak
        );
    }

    #[test]
    fn one_source_is_never_a_pass() {
        assert_eq!(exit_verdict(&[source("a", "1.2.3.4", "SG")]), Verdict::Untested);
        assert_eq!(exit_verdict(&[]), Verdict::Untested);
        assert_eq!(
            exit_verdict(&[source("a", "", ""), source("b", "1.2.3.4", "SG")]),
            Verdict::Untested
        );
    }

    // -- P2 ------------------------------------------------------------------

    #[test]
    fn an_echo_in_the_local_prefix_is_the_leak() {
        let local = vec!["2409:8a00:1234:5678::1".to_string()];
        let echoed = vec!["2409:8a00:1234:5678:aaaa:bbbb:cccc:dddd".to_string()];
        assert_eq!(ipv6_verdict(true, &echoed, &local), Verdict::Leak);
    }

    #[test]
    fn the_prefix_form_the_evidence_prints_still_matches() {
        // 2.3.1 field line: `echo=2409:8a50:4a4:4880:34d6:db8:dc8f:7b9;local=2409:8a50:4a4:4880::/64`
        // was judged `pass` because `/64` never parses as an address. This is that exact pair.
        let local = vec!["2409:8a50:4a4:4880::/64".to_string()];
        let echoed = vec!["2409:8a50:4a4:4880:34d6:db8:dc8f:7b9".to_string()];
        assert!(same_prefix64(&local[0], &echoed[0]));
        assert_eq!(ipv6_verdict(true, &echoed, &local), Verdict::Leak);

        // A different subscriber network is still not the local one.
        assert!(!same_prefix64("2409:8a50:4a4:4880::/64", "2409:8a50:4a4:5000::1"));
        assert_eq!(
            ipv6_verdict(true, &["2409:8a50:4a4:5000::1".to_string()], &local),
            Verdict::Pass
        );
        // Garbage on either side never counts as a match.
        assert!(!same_prefix64("::/64", "2409:8a50:4a4:4880::1"));
        assert!(!same_prefix64("-", "2409:8a50:4a4:4880::1"));
    }

    #[test]
    fn an_echo_from_somewhere_else_is_a_pass() {
        let local = vec!["2409:8a00:1234:5678::1".to_string()];
        let echoed = vec!["2001:db8:1:2::9".to_string()];
        assert_eq!(ipv6_verdict(true, &echoed, &local), Verdict::Pass);
    }

    #[test]
    fn silence_is_a_pass_only_when_there_is_nothing_to_leak() {
        assert_eq!(ipv6_verdict(true, &[], &["192.168.1.10".to_string()]), Verdict::Pass);
        assert_eq!(ipv6_verdict(true, &[], &["2409:8a00:1234:5678::1".to_string()]), Verdict::Untested);
        assert_eq!(ipv6_verdict(false, &[], &["2409:8a00::1".to_string()]), Verdict::Untested);
    }

    #[test]
    fn only_global_unicast_counts_as_a_public_v6() {
        assert!(is_public_ipv6("2409:8a00::1"));
        assert!(is_public_ipv6("2409:8a00::/64"));
        assert!(!is_public_ipv6("fe80::1"));
        assert!(!is_public_ipv6("fd00::1"));
        assert!(!is_public_ipv6("::1"));
        assert!(!is_public_ipv6("192.168.1.1"));
    }

    // -- P4 / P5 / P6 / P7 ---------------------------------------------------

    #[test]
    fn site_region_needs_both_operands() {
        assert_eq!(site_region_verdict("SG", "SG"), Verdict::Pass);
        assert_eq!(site_region_verdict("SG", "HK"), Verdict::Leak);
        assert_eq!(site_region_verdict("", "SG"), Verdict::Untested);
        assert_eq!(site_region_verdict("SG", ""), Verdict::Untested);
    }

    #[test]
    fn webrtc_only_passes_when_every_address_is_the_exit() {
        assert_eq!(webrtc_verdict(&["1.2.3.4".into(), "1.2.3.4".into()], "1.2.3.4"), Verdict::Pass);
        assert_eq!(webrtc_verdict(&["1.2.3.4".into(), "10.1.1.1".into()], "1.2.3.4"), Verdict::Leak);
        assert_eq!(webrtc_verdict(&[], "1.2.3.4"), Verdict::Untested);
        assert_eq!(webrtc_verdict(&["1.2.3.4".into()], ""), Verdict::Untested);
    }

    #[test]
    fn fake_ip_detection_and_the_compat_switch() {
        assert!(is_fake_ip("198.18.0.7"));
        assert!(is_fake_ip("198.19.255.1"));
        assert!(!is_fake_ip("198.20.0.1"));
        assert!(!is_fake_ip("not-an-ip"));
        assert_eq!(fake_ip_verdict(Some("198.18.0.7")), Verdict::Leak);
        assert_eq!(fake_ip_verdict(Some("104.18.32.7")), Verdict::Pass);
        assert_eq!(fake_ip_verdict(None), Verdict::Untested);
    }

    #[test]
    fn p7_reads_any_answer_and_only_a_fake_ip_leaks() {
        // The 2.3.1 field case: compat off, two domains answering real IPv6 (`2607:6bc0::10`). A clean
        // reading, not `untested`.
        assert_eq!(p7_verdict(true, None), Verdict::Pass);
        // A fake-IP answer is the leak, whatever the switch says — the reason word differs, not the verdict.
        assert_eq!(p7_verdict(true, Some("198.18.0.7")), Verdict::Leak);
        // No answer at all is the only "could not measure".
        assert_eq!(p7_verdict(false, None), Verdict::Untested);
    }

    #[test]
    fn p7_judges_each_core_by_its_own_pool_and_never_flags_cgnat_on_mihomo() {
        use crate::config::CoreKind;

        let mihomo = fake_ip_pool(CoreKind::Mihomo, "198.18.0.1/16");
        let fork = fake_ip_pool(CoreKind::ClashRs, "198.18.0.1/16");

        assert_eq!(mihomo.label(), "198.18.0.0/15");
        assert_eq!(fork.label(), "100.99.0.0/16,fd99:1234::/64");
        assert!(mihomo.contains("198.18.0.7"));
        assert!(mihomo.contains("198.19.255.1"));
        // 100.64.0.0/10 is CGNAT. A real CGNAT answer on the mihomo core is NOT a fake-IP leak.
        assert!(!mihomo.contains("100.99.0.7"));
        assert!(!is_fake_ip("100.99.0.7"));

        assert!(fork.contains("100.99.0.7"));
        assert!(fork.contains("fd99:1234::abcd"));
        assert!(!fork.contains("198.18.0.7"));

        // Same reading, two cores, two verdicts.
        assert_eq!(p7_verdict_for(true, Some("100.99.0.7"), &mihomo), Verdict::Pass);
        assert_eq!(p7_verdict_for(true, Some("100.99.0.7"), &fork), Verdict::Leak);
        assert_eq!(p7_verdict_for(true, Some("198.18.0.7"), &fork), Verdict::Pass);
        assert_eq!(p7_verdict_for(true, Some("fd99:1234::1"), &fork), Verdict::Leak);
        assert_eq!(fake_ip_verdict_in(Some("100.99.0.7"), &fork), Verdict::Leak);
        assert_eq!(fake_ip_verdict_in(Some("100.99.0.7"), &mihomo), Verdict::Pass);
    }

    /// v5.1: the field reading that produced a false green — under the fork, `claude.ai` answered
    /// `198.18.0.13`, a second tunnel's fake address, and P7 said `pass` because the address was not *ours*.
    #[test]
    fn p7_names_another_tunnels_fake_ip_instead_of_passing_it() {
        use crate::config::CoreKind;

        let mihomo = fake_ip_pool(CoreKind::Mihomo, "198.18.0.1/16");
        let fork = fake_ip_pool(CoreKind::ClashRs, "198.18.0.1/16");

        // The foreign witness is only foreign when it is outside the running core's own pool.
        assert_eq!(foreign_fake_ip(Some("198.18.0.13"), &fork), Some("198.18.0.13".to_string()));
        assert_eq!(foreign_fake_ip(Some("198.18.0.13"), &mihomo), None);
        assert_eq!(foreign_fake_ip(Some("100.99.0.13"), &fork), None);
        assert_eq!(foreign_fake_ip(Some("47.129.128.212"), &fork), None);
        assert_eq!(foreign_fake_ip(None, &fork), None);

        // The verdict: a foreign pool answer is a leak even though it is not our fake IP.
        assert_eq!(
            p7_verdict_for_with_foreign(true, None, Some("198.18.0.13"), &fork),
            Verdict::Leak
        );
        assert_eq!(p7_verdict_for_with_foreign(true, None, Some("198.18.0.13"), &mihomo), Verdict::Pass);
        assert_eq!(
            p7_verdict_for_with_foreign(true, Some("100.99.0.4"), None, &fork),
            Verdict::Leak,
            "our own fake IP still reads `leak` through the old path"
        );
        assert_eq!(
            p7_verdict_for_with_foreign(true, None, None, &fork),
            Verdict::Pass,
            "a real public answer is still a pass"
        );
        assert_eq!(
            p7_verdict_for_with_foreign(false, None, Some("198.18.0.13"), &fork),
            Verdict::Untested,
            "nothing measured stays untested"
        );
    }

    #[test]
    fn p7_pool_follows_the_generated_core_config() {
        use crate::config::CoreKind;

        // An explicit mihomo override replaces the default /15.
        let custom = fake_ip_pool(CoreKind::Mihomo, "10.10.0.1/16");
        assert!(custom.contains("10.10.5.6"));
        assert!(!custom.contains("198.18.0.7"));

        let fork_yaml = "dns:\n  enable: true\n  enhanced-mode: fake-ip\n  fake-ip-range: 100.99.0.1/16\n  fake-ip-range6: \"fd99:1234::1/64\"\n";
        assert_eq!(
            fake_ip_pool_from_core_yaml(CoreKind::ClashRs, fork_yaml),
            Some(fake_ip_pool(CoreKind::ClashRs, "198.18.0.1/16"))
        );
        // The mihomo rendered /16 stays the conservative /15 reading.
        let mihomo_yaml = "dns:\n  fake-ip-range: 198.18.0.1/16\n";
        assert_eq!(
            fake_ip_pool_from_core_yaml(CoreKind::Mihomo, mihomo_yaml),
            Some(fake_ip_pool(CoreKind::Mihomo, "198.18.0.1/16"))
        );
        assert_eq!(fake_ip_pool_from_core_yaml(CoreKind::ClashRs, "dns:\n  enable: true\n"), None);
        assert!(FakeIpPool::from_cidrs(["not-a-cidr"]).is_empty());
        assert!(!fork_yaml.contains("198.18"));
    }

    #[test]
    fn a_known_leak_is_keyed_by_probe_and_evidence() {
        let first = ProbeResult::leak(ProbeId::P5, "exit-mismatch", "public=1.2.3.4;exit=5.6.7.8", 30, "direct-udp");
        let same = ProbeResult::leak(ProbeId::P5, "exit-mismatch", "public=1.2.3.4;exit=5.6.7.8", 44, "direct-udp");
        let other = ProbeResult::leak(ProbeId::P5, "exit-mismatch", "public=1.2.3.9;exit=5.6.7.8", 30, "direct-udp");
        let known = KnownLeak::of(&first, "2026-12-29 06:17:00");
        assert_eq!(known.probe, "p5");
        assert_eq!(known.first_seen, "2026-12-29 06:17:00");
        // Same probe, same readings, different timing: the same leak.
        assert_eq!(KnownLeak::fingerprint_of(&first), KnownLeak::fingerprint_of(&same));
        // A changed reading is a new variant with its own first-seen.
        assert_ne!(KnownLeak::fingerprint_of(&first), KnownLeak::fingerprint_of(&other));
    }

    #[test]
    fn system_proxy_only_leaks_on_a_dead_loopback() {
        assert_eq!(system_proxy_verdict(0, "127.0.0.1:7890", None), Verdict::Pass);
        assert_eq!(system_proxy_verdict(1, "127.0.0.1:7890", Some(true)), Verdict::Pass);
        assert_eq!(system_proxy_verdict(1, "127.0.0.1:7890", Some(false)), Verdict::Leak);
        assert_eq!(system_proxy_verdict(1, "127.0.0.1:7890", None), Verdict::Untested);
        assert_eq!(system_proxy_verdict(1, "10.0.0.9:8080", None), Verdict::Untested);
        assert_eq!(system_proxy_verdict(1, "", None), Verdict::Pass);
    }

    #[test]
    fn loopback_entries_are_found_in_any_of_the_wininet_shapes() {
        assert_eq!(loopback_endpoint("127.0.0.1:11808"), Some("127.0.0.1:11808".to_string()));
        assert_eq!(
            loopback_endpoint("http=127.0.0.1:8080;https=127.0.0.1:8080"),
            Some("127.0.0.1:8080".to_string())
        );
        assert_eq!(loopback_endpoint("localhost:7897"), Some("localhost:7897".to_string()));
        assert_eq!(loopback_endpoint("10.0.0.9:8080"), None);
    }

    // -- status object -------------------------------------------------------

    #[test]
    fn patch_items_are_derived_from_the_leaks_in_j4_order() {
        let report = AuditReport {
            tier: Some(AuditTier::LeakFound),
            probes: vec![leak(ProbeId::P2), leak(ProbeId::P6), pass(ProbeId::P1), leak(ProbeId::P4)],
            ..Default::default()
        };
        let status = AuditStatus { state: "leak-found".to_string(), last: Some(report), ..Default::default() };
        // P4 is J4.5: told, never patched. P2/P6 map to j4.1/j4.3 in that order.
        assert_eq!(status.patchable(), vec!["j4.1", "j4.3"]);
        assert_eq!(status.leaks(), 3);
    }

    #[test]
    fn a_v4_only_tunnel_offers_no_j4_1() {
        // 2.3.1 field, 07:43: j4.1 on a v4-only tunnel took over, re-checked the same p2 leak and rolled
        // back. The item must not be listed when the tunnel cannot carry the leak away.
        let v6_only = AuditReport {
            tier: Some(AuditTier::LeakFound),
            probes: vec![leak(ProbeId::P2), pass(ProbeId::P1), pass(ProbeId::P4)],
            ..Default::default()
        };
        let status = AuditStatus { state: "leak-found".to_string(), last: Some(v6_only), ..Default::default() };
        assert_eq!(status.patchable_when(false), Vec::<&str>::new());
        assert_eq!(status.patchable_when(true), vec!["j4.1"]);
        assert!(status.j4_1_blocked_by_v6(false));
        assert!(!status.j4_1_blocked_by_v6(true));

        // A co-existing P6 leak keeps its own fixer: j4.3 can still clear the residue, the v6 gate is only
        // about j4.1.
        let both = AuditReport {
            tier: Some(AuditTier::LeakFound),
            probes: vec![leak(ProbeId::P2), leak(ProbeId::P6)],
            ..Default::default()
        };
        let status = AuditStatus { state: "leak-found".to_string(), last: Some(both), ..Default::default() };
        assert_eq!(status.patchable_when(false), vec!["j4.3"]);
        assert!(status.j4_1_blocked_by_v6(false), "j4.1 itself is still gated");

        // No P2 leak, nothing gated.
        let residue = AuditReport {
            tier: Some(AuditTier::LeakFound),
            probes: vec![leak(ProbeId::P6)],
            ..Default::default()
        };
        let status = AuditStatus { state: "leak-found".to_string(), last: Some(residue), ..Default::default() };
        assert!(!status.j4_1_blocked_by_v6(false));
    }

    #[test]
    fn an_absent_audit_block_in_an_old_snapshot_reads_as_inactive() {
        let status: AuditStatus = serde_json::from_str("{}").expect("default");
        assert!(!status.is_active());
        assert_eq!(status.state_enum(), None);
        assert_eq!(status.tier(), None);
        assert!(status.patchable().is_empty());
    }

    #[test]
    fn a_full_status_round_trips_through_json() {
        let report = AuditReport {
            id: 4,
            trigger: "service-start".to_string(),
            tier: Some(AuditTier::PassedWithUntested),
            probes: vec![pass(ProbeId::P1), untested(ProbeId::P3)],
            exit_ip: "1.2.3.4".to_string(),
            ..Default::default()
        };
        let status = AuditStatus {
            state: "passed".to_string(),
            phase: "idle".to_string(),
            last: Some(report),
            ..Default::default()
        };
        let text = serde_json::to_string(&status).expect("serialize");
        assert!(text.contains("\"state\":\"passed\""), "{text}");
        assert!(text.contains("\"tier\":\"passed-with-untested\""), "{text}");
        assert!(text.contains("\"probe\":\"p3\""), "{text}");
        let back: AuditStatus = serde_json::from_str(&text).expect("parse");
        assert_eq!(back, status);
    }

    #[test]
    fn first_ip_reads_bare_json_and_prose_bodies() {
        assert_eq!(first_ip("1.2.3.4"), Some("1.2.3.4".parse().unwrap()));
        assert_eq!(first_ip("{\"ip\":\"5.6.7.8\"}"), Some("5.6.7.8".parse().unwrap()));
        assert_eq!(first_ip("current IP: 9.9.9.9 from SG"), Some("9.9.9.9".parse().unwrap()));
        assert_eq!(first_ip("2409:8a00::1"), Some("2409:8a00::1".parse().unwrap()));
        assert_eq!(first_ip("nothing here"), None);
    }

    #[test]
    fn j4_8_triggers_on_a_p2_p5_or_foreign_fake_ip_leak_from_this_round() {
        let report = |probes: Vec<ProbeResult>| AuditReport {
            tier: Some(AuditTier::LeakFound),
            probes,
            ..Default::default()
        };
        // The field shape of 2.3.1: p2 leak + p5 leak → both trigger.
        let both = AuditStatus {
            state: "leak-found".to_string(),
            last: Some(report(vec![leak(ProbeId::P2), leak(ProbeId::P5), pass(ProbeId::P1)])),
            ..Default::default()
        };
        assert_eq!(both.kill_trigger_leaks(), vec!["p2", "p5"]);
        assert_eq!(kill_trigger_word(&both.kill_trigger_leaks()), "p2+p5");

        // p7 alone, a sentinel p3 leak, and an `untested` p5 trigger nothing (K2.2).
        let p7_only = AuditStatus {
            state: "leak-found".to_string(),
            last: Some(report(vec![leak(ProbeId::P7), pass(ProbeId::P1)])),
            ..Default::default()
        };
        assert!(p7_only.kill_trigger_leaks().is_empty());
        let sentinel = AuditStatus {
            state: "leak-found".to_string(),
            last: Some(report(vec![leak(ProbeId::P3)])),
            ..Default::default()
        };
        assert!(sentinel.kill_trigger_leaks().is_empty());
        let p5_untested = AuditStatus {
            state: "passed-with-untested".to_string(),
            last: Some(report(vec![untested(ProbeId::P5)])),
            ..Default::default()
        };
        assert!(p5_untested.kill_trigger_leaks().is_empty());
    }

    #[test]
    fn a_p7_foreign_fake_ip_leak_opens_the_strong_kill_but_a_compat_off_one_does_not() {
        // 6.0.1 (2026-12-31 field): the round's only leak was "another app's fake-IP pool answers our
        // lookups" — the overview said fix it, the card offered nothing. The narrow fix: that exact reason
        // may trigger j4.8, because the remedy is removing the adapter that owns the pool.
        let with_reason = |reason: &str| AuditStatus {
            state: "leak-found".to_string(),
            last: Some(AuditReport {
                tier: Some(AuditTier::LeakFound),
                probes: vec![
                    ProbeResult::leak(ProbeId::P7, reason, "sample=claude.ai=198.18.0.17", 2, "system"),
                    pass(ProbeId::P1),
                ],
                ..Default::default()
            }),
            ..Default::default()
        };
        assert_eq!(with_reason("foreign-fake-ip").kill_trigger_leaks(), vec!["p7"]);
        assert_eq!(kill_trigger_word(&with_reason("foreign-fake-ip").kill_trigger_leaks()), "p7");
        // Our own core answering with fake IPs is the compat patch's job, never a device removal.
        assert!(with_reason("compat-off").kill_trigger_leaks().is_empty());
        // And the reasonless p7 leak of the older tests stays out too.
        assert!(with_reason("inconsistent").kill_trigger_leaks().is_empty());
    }

    #[test]
    fn the_j4_8_gate_says_which_door_closed() {
        let open = KillGate {
            trigger_leaks: vec!["p5".to_string()],
            foreign_devices: 1,
            upstream_up: true,
            ..Default::default()
        };
        assert_eq!(kill_decision(&open), KillDecision::Offer);

        // Every skip is its own word, in the order the operator reads them.
        let cases: [(KillGate, &'static str); 8] = [
            (KillGate { trigger_leaks: vec![], ..open.clone() }, "no-leak"),
            (KillGate { foreign_devices: 0, ..open.clone() }, "no-foreign-device"),
            (KillGate { foreign_devices: 0, foreign_off_path: 2, ..open.clone() }, "foreign-no-default-route"),
            (KillGate { upstream_up: false, ..open.clone() }, "upstream-down"),
            (KillGate { patching: true, ..open.clone() }, "patching"),
            (KillGate { silenced: true, ..open.clone() }, "silenced"),
            (KillGate { cooling: true, ..open.clone() }, "cooling"),
            (KillGate { capped: true, ..open.clone() }, "capped"),
        ];
        for (gate, word) in cases {
            assert_eq!(kill_decision(&gate), KillDecision::Skip(word), "{word}");
        }

        // The operator's own "no" outranks the timers: a cooling device that was also refused reads as refused,
        // so the card can say "you said no" instead of a vague "not now".
        let both = KillGate { cooling: true, silenced: true, ..open.clone() };
        assert_eq!(kill_decision(&both), KillDecision::Skip("silenced"));
    }

    #[test]
    fn the_offer_names_the_path_device_and_never_a_residual_node() {
        // The 3rd-rectification field machine: two residual Wintun nodes and one live `Meta` on the default route.
        let candidates = vec![
            KillCandidate {
                instance_id: "SWD\\WINTUN\\x".to_string(),
                friendly_name: "Xray Tunnel".to_string(),
                class: "unknown".to_string(),
                evidence: "name-not-ours,stale-node".to_string(),
                status: "Unknown".to_string(),
                if_index: 0,
                carries_default: false,
                stale: true,
            },
            KillCandidate {
                instance_id: "SWD\\WINTUN\\t".to_string(),
                friendly_name: "Tailscale Tunnel".to_string(),
                class: "foreign".to_string(),
                evidence: "name-not-ours,desc-other-product".to_string(),
                status: "OK".to_string(),
                if_index: 5,
                carries_default: false,
                stale: false,
            },
            KillCandidate {
                instance_id: "SWD\\WINTUN\\m".to_string(),
                friendly_name: "Meta Tunnel".to_string(),
                class: "foreign".to_string(),
                evidence: "foreign-holder,route-holds-default".to_string(),
                status: "OK".to_string(),
                if_index: 20,
                carries_default: true,
                stale: false,
            },
        ];
        let chosen = kill_offer_target(&candidates).expect("the path device is offerable");
        assert_eq!(chosen.friendly_name, "Meta Tunnel");

        // Two path devices: the one a running core is named on wins, not whichever came first in the table.
        let mut both_path = candidates.clone();
        both_path[1].carries_default = true;
        both_path[1].evidence = "name-not-ours,desc-other-product,route-holds-default".to_string();
        assert_eq!(kill_offer_target(&both_path).expect("offerable").friendly_name, "Meta Tunnel");

        // Nothing on the path: no offer, whatever else the table says.
        let mut off_path = candidates.clone();
        for candidate in &mut off_path {
            candidate.carries_default = false;
        }
        assert!(kill_offer_target(&off_path).is_none());
    }

    #[test]
    fn an_old_snapshot_without_a_kill_block_still_reads() {
        // Migration: 2.3.1/3.0 status files have no `kill` key; the block defaults to "nothing to say".
        let status: AuditStatus = serde_json::from_str(r#"{"state":"leak-found","patchItem":""}"#).expect("parse");
        assert_eq!(status.kill, KillStatus::default());
        assert!(!status.kill.restore);
        assert!(status.kill.candidates.is_empty());
    }
}
