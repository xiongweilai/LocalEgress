//! The thunder check, actually executed (spec S/P/J/M/L of the milestone reform).
//!
//! The service owns the measurement; the window only projects `status.json`. Three things live here:
//!
//! * **the wait** (S1–S3): a new service does not build a TUN first, it waits for the upstream to prove it
//!   can carry a request, and says so while it waits;
//! * **the seven probes** (P1–P7): each one measured through the path the user's traffic takes, with a
//!   three-valued result and the evidence line the spec asks for;
//! * **the triggers** (S5–S6): a manual request file, an upstream change, an expired report — all merged by
//!   one debounce so a flapping upstream cannot write a hundred reports.
//!
//! Honesty rules that shaped the code:
//!
//! * a request that could not be made is `untested` with the reason, never `pass` (2.2.14's silent skip);
//! * the DNS probe can only *prove* a leak (a Chinese public resolver in the resolver list) and is otherwise
//!   `untested` — a configuration is not a measurement (U9 stays open on purpose);
//! * the WebRTC probe is a real STUN binding request, because "public address as the world sees it" cannot
//!   be faked from another probe's answer.

use std::fs;
use std::net::{IpAddr, SocketAddr, TcpStream, ToSocketAddrs, UdpSocket};
use std::time::{Duration, Instant};

use le_core::audit::{
    exit_verdict, ipv6_verdict, site_region_verdict, system_proxy_verdict, webrtc_verdict, AuditEvent, AuditReport,
    AuditState, AuditStatus, AuditTier, ExitSource, KnownLeak, ProbeId, ProbeResult, Verdict,
};
use le_core::config::{CoreKind, LocalEgressConfig, UpstreamKind};
use le_core::fsx::{local_stamp, read_text, RotatingLogger};
use le_core::probe::{fetch_via_proxy, handshake_kind, Endpoint, IpProbe};
use le_core::status::StatusSnapshot;
use le_core::win::{netinfo, system_proxy};
use le_core::AppPaths;

use serde::{Deserialize, Serialize};

/// How long one readiness answer (port + one real request) may take.
const READY_TIMEOUT: Duration = Duration::from_secs(4);
/// The lightweight readiness watch re-checks this often while the service is in standby.
const READY_POLL: Duration = Duration::from_secs(6);

/// Resolvers that belong to Chinese ISPs / public DNS. Their presence in the OS resolver list is the only
/// thing the DNS probe can prove without an external leak-test service (U9).
const CN_RESOLVERS: [&str; 6] =
    ["114.114.114.114", "114.114.115.115", "223.5.5.5", "223.6.6.6", "119.29.29.29", "180.76.76.76"];

/// The three exit-address sources P1 asks, in order. Two answers are the minimum for agreement.
fn exit_endpoints() -> Vec<Endpoint> {
    vec![
        Endpoint::new("ip-api.com", 80, "/json/?fields=status,countryCode,query,as"),
        Endpoint::new("ipwho.is", 80, "/"),
        Endpoint::new("api.ipify.org", 80, "/"),
    ]
}

/// IPv6 echo services, asked over HTTPS through the upstream (T1.1, 2.3.1).
///
/// 2.3.0 asked three plain-HTTP endpoints. Every one of them answers `301` to `https://…`, so the probe read
/// a redirect page and reported `response could not be parsed` — and, because the parser accepted IPv4 only,
/// an IPv6 answer would have been rejected too. Both halves are fixed: this list is TLS-only, and
/// [`parse_payload`] reads IPv6. All three are optional — silence is reported per source, never assumed.
fn ipv6_endpoints() -> Vec<Endpoint> {
    vec![
        // Bare address, no country field: the echo is all P2 needs.
        Endpoint::new("v6.ident.me", 443, "/"),
        Endpoint::new("api6.ipify.org", 443, "/"),
        Endpoint::new("ipv6.icanhazip.com", 443, "/"),
    ]
}

/// Region echoes for P4, asked over HTTPS through the upstream (T1.2, 2.3.1).
///
/// `cdn-cgi/trace` answers `loc=SG` in plain text; `ipinfo.io/country` answers a bare two-letter code. Both
/// are the site's own view of the address the request came from, which is exactly P4's comparison operand —
/// they never read P1's exit country, so a P4 `pass` cannot be a restatement of P1.
fn region_endpoints() -> Vec<Endpoint> {
    vec![
        Endpoint::new("www.cloudflare.com", 443, "/cdn-cgi/trace"),
        Endpoint::new("ipinfo.io", 443, "/country"),
    ]
}

// ---------------------------------------------------------------------------
// readiness (S2)
// ---------------------------------------------------------------------------

/// S2's two questions: the socket answers **and** a request through it comes back with an address.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Ready {
    pub ready: bool,
    /// `port-closed` | `exit-request-failed` | `resolve-failed` | "" when ready.
    pub reason: String,
    pub evidence: String,
}

impl Ready {
    fn no(reason: &str, evidence: impl Into<String>) -> Self {
        Self { ready: false, reason: reason.to_string(), evidence: tidy(evidence.into()) }
    }

    fn yes(evidence: impl Into<String>) -> Self {
        Self { ready: true, reason: String::new(), evidence: tidy(evidence.into()) }
    }
}

/// S2.2 only, for the gate: the port answers and one real request returns an address.
pub fn upstream_ready(settings: &LocalEgressConfig) -> Ready {
    let Some(address) = resolve(&settings.upstream.host, settings.upstream.port) else {
        return Ready::no("resolve-failed", format!("{}:{}", settings.upstream.host, settings.upstream.port));
    };
    // S2.1 — the existing follow mechanism's handshake, reused rather than reinvented.
    match handshake_kind(settings.upstream.kind, &settings.upstream.host, settings.upstream.port, READY_TIMEOUT) {
        Ok(answer) => {
            // S2.2 — a port that answers with nothing behind it is not ready.
            match fetch_via_proxy(settings.upstream.kind, address, &Endpoint::default(), READY_TIMEOUT) {
                Ok(probe) if !probe.ip.is_empty() => {
                    Ready::yes(format!("handshake={}ms;exit={}", answer.millis, probe.ip))
                }
                Ok(_) => Ready::no("exit-request-failed", "empty address through the upstream"),
                Err(err) => Ready::no("exit-request-failed", err.to_string()),
            }
        }
        Err(err) => Ready::no("port-closed", err.to_string()),
    }
}

/// The cheap half: is the socket still there? Used by the standby heartbeat every few seconds.
pub fn upstream_socket_alive(settings: &LocalEgressConfig) -> bool {
    if settings.upstream.host.trim().is_empty() || settings.upstream.port == 0 {
        return false;
    }
    match resolve(&settings.upstream.host, settings.upstream.port) {
        Some(address) => TcpStream::connect_timeout(&address, Duration::from_millis(600)).is_ok(),
        None => false,
    }
}

fn resolve(host: &str, port: u16) -> Option<SocketAddr> {
    (host, port).to_socket_addrs().ok()?.next()
}

// ---------------------------------------------------------------------------
// one report
// ---------------------------------------------------------------------------

/// The measurements, with the config that decides where to ask.
struct Probes<'a> {
    settings: &'a LocalEgressConfig,
    watcher: &'a RotatingLogger,
    timeout: Duration,
    retry: u32,
    sites: &'a [String],
    /// G1: the core the service is actually running right now, not the one `settings` was read with.
    /// The P7 evidence line and the pool it judges against both come from this.
    core: CoreKind,
    /// P7 core-aware extension: the fake-IP pool of the core running right now.
    fake_pool: le_core::audit::FakeIpPool,
}

/// Read P7's fake-IP pool from the config the *current* core starts with, so a switch to the fork core
/// changes the judged range with it. `settings` may still carry the boot-time core (G1's exact fault);
/// only `core` decides which generated config is read. A lab root with no generated config falls back
/// to that core kind's default; neither path invents a pool.
fn core_fake_ip_pool(core: CoreKind, settings: &LocalEgressConfig) -> le_core::audit::FakeIpPool {
    fake_pool_for_paths(&AppPaths::discover(), core, settings)
}

fn fake_pool_for_paths(
    paths: &AppPaths,
    core: CoreKind,
    settings: &LocalEgressConfig,
) -> le_core::audit::FakeIpPool {
    let file = paths.generated_config_for(core);
    if let Ok(text) = fs::read_to_string(&file) {
        if let Some(pool) = le_core::audit::fake_ip_pool_from_core_yaml(core, &text) {
            return pool;
        }
    }
    le_core::audit::fake_ip_pool(core, &settings.dns.fake_ip_range)
}

/// G1: the P7 evidence line, built from the live core and its pool rather than from the config the
/// service booted with. Pure so a core switch can be checked as two exact lines without touching the
/// network.
fn p7_evidence(
    core: CoreKind,
    pool: &le_core::audit::FakeIpPool,
    compat_on: bool,
    readings: &[String],
    fake: Option<&str>,
    foreign: Option<&str>,
) -> String {
    let mut evidence = format!(
        "core={};pool={};compat={};sample={}",
        core.as_str(),
        pool.label(),
        if compat_on { "on" } else { "off" },
        join(readings, ";")
    );
    if let Some(fake) = fake {
        evidence.push_str(&format!(";fake={fake}"));
    }
    // v5.1: name the other tunnel's pool explicitly, so the line itself says why the probe failed.
    if let Some(foreign) = foreign {
        evidence.push_str(&format!(";foreign-fake={foreign};reason=foreign-fake-ip"));
    }
    evidence
}

impl<'a> Probes<'a> {
    fn proxy(&self) -> Option<(UpstreamKind, SocketAddr)> {
        let host = self.settings.upstream.host.trim();
        if host.is_empty() || self.settings.upstream.port == 0 {
            return None;
        }
        resolve(host, self.settings.upstream.port).map(|address| (self.settings.upstream.kind, address))
    }

    fn path(&self) -> String {
        match self.settings.upstream.kind {
            UpstreamKind::Socks5 => "upstream-socks5".to_string(),
            UpstreamKind::Http => "upstream-http".to_string(),
        }
    }

    /// One reading through the upstream. The probe functions below decide what a failed read means.
    fn fetch(&self, endpoint: &Endpoint) -> Result<IpProbe, String> {
        let Some((kind, proxy)) = self.proxy() else {
            return Err("no upstream configured".to_string());
        };
        fetch_via_proxy(kind, proxy, endpoint, self.timeout).map_err(|err| err.to_string())
    }

    /// The raw text of one HTTPS reading — what P4's region echoes answer. Failures come back as a
    /// structured token (`timeout`, `http-301`, `payload:html`, `transport:…`), never a clipped sentence.
    fn fetch_https_text(&self, endpoint: &Endpoint) -> Result<String, String> {
        let Some((kind, proxy)) = self.proxy() else {
            return Err("no-upstream".to_string());
        };
        le_core::probe::fetch_https_text_via_proxy(kind, proxy, endpoint, self.timeout)
            .map_err(|err| le_core::probe::failure_code(&err))
    }

    /// The first AAAA address for `host`, resolved by DoH through the upstream (2.3.1, T1.1). The local
    /// resolver is exactly what P2 cannot trust: it stubs these names into `198.18.0.0/15`, so a by-name
    /// connect never leaves the machine.
    fn resolve_aaaa(&self, host: &str) -> Result<IpAddr, String> {
        let Some((kind, proxy)) = self.proxy() else {
            return Err("no-upstream".to_string());
        };
        match le_core::probe::resolve_aaaa_via_doh(kind, proxy, host, self.timeout) {
            Ok(list) => list.into_iter().next().ok_or_else(|| "doh-no-aaaa".to_string()),
            Err(err) => Err(format!("doh:{}", le_core::probe::failure_code(&err))),
        }
    }

    // -- P1 ---------------------------------------------------------------

    fn p1(&self) -> ProbeResult {
        let started = Instant::now();
        let mut sources: Vec<ExitSource> = Vec::new();
        let mut failures: Vec<String> = Vec::new();
        for endpoint in exit_endpoints() {
            if sources.len() >= 2 {
                break;
            }
            match self.fetch(&endpoint) {
                Ok(probe) if !probe.ip.is_empty() => sources.push(ExitSource {
                    name: endpoint.host.clone(),
                    ip: probe.ip,
                    country: probe.country,
                    asn: String::new(),
                }),
                Ok(_) => failures.push(format!("{}:empty", endpoint.host)),
                Err(err) => failures.push(format!("{}:{}", endpoint.host, short(&err))),
            }
        }
        let verdict = exit_verdict(&sources);
        let millis = elapsed(started);
        let path = self.path();
        match verdict {
            Verdict::Pass => ProbeResult::pass(ProbeId::P1, readings(&sources, &failures), millis, path),
            Verdict::Leak => ProbeResult::leak(
                ProbeId::P1,
                if sources.len() < 2 { "single-source" } else { "inconsistent" },
                readings(&sources, &failures),
                millis,
                path,
            ),
            Verdict::Untested => {
                let reason = if sources.is_empty() { "no-source" } else { "single-source" };
                ProbeResult::untested(ProbeId::P1, reason, readings(&sources, &failures), millis, path)
            }
        }
    }

    // -- P2 ---------------------------------------------------------------

    fn p2(&self) -> ProbeResult {
        let started = Instant::now();
        // One `/64` per subscriber network: a temporary address and a stable one on the same adapter are the
        // same leak, and the evidence line should not print the same prefix twice under two lengths.
        let mut local: Vec<String> = Vec::new();
        for (_, address, _prefix) in netinfo::public_ipv6() {
            let prefix = netinfo::prefix64(IpAddr::V6(address), 64);
            if !local.contains(&prefix) {
                local.push(prefix);
            }
        }
        let mut echoed: Vec<String> = Vec::new();
        let mut answered = false;
        // T1.1: one entry per source, kept even when it failed — a single `failed=` blob used to clip the
        // reasons into half-words, and a source that answered while another failed was indistinguishable.
        let mut per_source: Vec<String> = Vec::new();
        for endpoint in ipv6_endpoints() {
            // 2.3.1: the local resolver answers these names with `198.18.0.0/15` stubs, so the name has to be
            // resolved by DoH **through the upstream** and the connection has to be pinned to that address.
            // The reading itself stays direct — that is what makes an answer here a leak.
            let address = match self.resolve_aaaa(&endpoint.host) {
                Ok(address) => address,
                Err(code) => {
                    per_source.push(format!("{}={}", endpoint.host, code));
                    continue;
                }
            };
            match le_core::probe::fetch_https_pinned(&endpoint, address, self.timeout)
                .map_err(|err| le_core::probe::failure_code(&err))
            {
                Ok(probe) => {
                    // The echo body is the address the world sees; only an IPv6 counts as an echo here, a
                    // v4 answer means the service itself is reachable over v4 and says nothing about v6.
                    if probe.ip.parse::<std::net::Ipv6Addr>().is_ok() {
                        answered = true;
                        if !echoed.contains(&probe.ip) {
                            echoed.push(probe.ip.clone());
                        }
                        per_source.push(format!("{}={}", endpoint.host, probe.ip));
                    } else {
                        per_source.push(format!(
                            "{}={}",
                            endpoint.host,
                            if probe.ip.is_empty() { "empty" } else { "v4-only" }
                        ));
                    }
                }
                Err(code) => per_source.push(format!("{}={}", endpoint.host, code)),
            }
        }
        let millis = elapsed(started);
        // T1.1 (2.3.1 field, 07:42): the row said `path=upstream-socks5` next to a reading that went direct —
        // the path word has to describe where the echo was **read**, which is the direct half. Resolution
        // still goes through the upstream, and `sources=…` already names that.
        let path = "direct-v6".to_string();
        let evidence = format!(
            "echo={};local={};sources={}",
            join(&echoed, ","),
            join(&local, ","),
            join(&per_source, ";")
        );
        let verdict = ipv6_verdict(answered, &echoed, &local);
        let reason = match verdict {
            Verdict::Pass if echoed.is_empty() => "no-public-ipv6",
            Verdict::Pass => "",
            Verdict::Leak => "local-prefix-echoed",
            Verdict::Untested => {
                if !answered {
                    "no-echo-source"
                } else {
                    "echoed-none"
                }
            }
        };
        match verdict {
            Verdict::Pass => ProbeResult::pass(ProbeId::P2, evidence, millis, path),
            Verdict::Leak => ProbeResult::leak(ProbeId::P2, reason, evidence, millis, path),
            Verdict::Untested => ProbeResult::untested(ProbeId::P2, reason, evidence, millis, path),
        }
    }

    // -- P3 ---------------------------------------------------------------

    fn p3(&self) -> ProbeResult {
        let started = Instant::now();
        let servers = netinfo::dns_servers();
        let list: Vec<String> = servers.iter().map(|(adapter, address)| format!("{}@{}", address, adapter.replace(' ', "_"))).collect();
        let cn: Vec<String> = servers
            .iter()
            .filter(|(_, address)| CN_RESOLVERS.contains(&address.to_string().as_str()))
            .map(|(_, address)| address.to_string())
            .collect();
        let millis = elapsed(started);
        if servers.is_empty() {
            return ProbeResult::untested(
                ProbeId::P3,
                "no-resolver-config",
                "resolvers=none",
                millis,
                "system",
            );
        }
        if !cn.is_empty() {
            return ProbeResult::leak(
                ProbeId::P3,
                "cn-resolver-configured",
                format!("resolvers={}", join(&list, ";")),
                millis,
                "system",
            );
        }
        // Non-Chinese resolvers are the right *configuration*, but a configuration is not a measurement:
        // which server actually answered cannot be observed without a leak-test service (U9).
        ProbeResult::untested(
            ProbeId::P3,
            "owner-unverified",
            format!("resolvers={}", join(&list, ";")),
            millis,
            "system",
        )
    }

    // -- P4 ---------------------------------------------------------------

    /// The key site's region against the P1 exit country.
    ///
    /// T1.2 (2.3.1): Google's redirect used to be the only operand, and a modern Google answers `200`, so P4
    /// was permanently `untested(region-not-exposed)`. The ladder is now: the key site's own redirect first,
    /// then two region echoes asked through the same upstream over TLS (Cloudflare's `loc=` trace and
    /// ipinfo's bare country code). Both echoes are the **site's** view of the request's address; neither reads
    /// P1's answer, so a P4 pass is an independent reading and not a restatement of P1.
    ///
    /// A region that no source exposes stays `untested(region-not-exposed)`; a P1 exit country that is missing
    /// stays `untested` because the comparison has no second operand.
    fn p4(&self, exit_country: &str) -> ProbeResult {
        let started = Instant::now();
        let Some((kind, proxy)) = self.proxy() else {
            return ProbeResult::untested(ProbeId::P4, "no-upstream", "", elapsed(started), "none");
        };
        let mut seen: Vec<String> = Vec::new();
        let mut tried: Vec<String> = Vec::new();
        let mut region = String::new();
        let mut region_source = "";
        for site in self.sites.iter().take(2) {
            let endpoint = Endpoint::new(site.clone(), 80, "/");
            tried.push(site.clone());
            match le_core::probe::head_via_proxy(kind, proxy, &endpoint, self.timeout) {
                Ok(head) => {
                    let found = region_from_location(&head.location);
                    seen.push(format!(
                        "{site}:{}",
                        found.clone().unwrap_or_else(|| format!("status{}", head.status))
                    ));
                    if let Some(found) = found {
                        region = found;
                        region_source = "key-site-redirect";
                        break;
                    }
                }
                Err(err) => seen.push(format!("{site}:{}", le_core::probe::failure_code(&err))),
            }
        }
        if region.is_empty() {
            for endpoint in region_endpoints() {
                match self.fetch_https_text(&endpoint) {
                    Ok(body) => {
                        let found = if endpoint.host.starts_with("www.cloudflare.com") {
                            region_from_trace(&body)
                        } else {
                            region_from_country_body(&body)
                        };
                        seen.push(format!("{}={}", endpoint.host, found.clone().unwrap_or_else(|| "no-region".to_string())));
                        if let Some(found) = found {
                            region = found;
                            region_source = if endpoint.host.starts_with("www.cloudflare.com") { "cloudflare-trace" } else { "ipinfo-country" };
                            break;
                        }
                    }
                    Err(code) => seen.push(format!("{}={}", endpoint.host, code)),
                }
            }
        }
        let millis = elapsed(started);
        let evidence = format!(
            "site={};seen={};region={};exit={}",
            join(&tried, ","),
            join(&seen, ";"),
            if region.is_empty() { "-".to_string() } else { format!("{region}@{region_source}") },
            if exit_country.is_empty() { "-" } else { exit_country }
        );
        let verdict = site_region_verdict(&region, exit_country);
        match verdict {
            Verdict::Pass => ProbeResult::pass(ProbeId::P4, evidence, millis, self.path()),
            Verdict::Leak => ProbeResult::leak(ProbeId::P4, "region-mismatch", evidence, millis, self.path()),
            Verdict::Untested => ProbeResult::untested(ProbeId::P4, "region-not-exposed", evidence, millis, self.path()),
        }
    }

    // -- P5 ---------------------------------------------------------------

    fn p5(&self, exit_ip: &str) -> ProbeResult {
        let started = Instant::now();
        match stun_public_address(&self.timeout) {
            Ok(addresses) => {
                let verdict = webrtc_verdict(&addresses, exit_ip);
                let millis = elapsed(started);
                let evidence = format!("public={};exit={}", join(&addresses, ","), if exit_ip.is_empty() { "-" } else { exit_ip });
                match verdict {
                    Verdict::Pass => ProbeResult::pass(ProbeId::P5, evidence, millis, "direct-udp"),
                    Verdict::Leak => ProbeResult::leak(ProbeId::P5, "exit-mismatch", evidence, millis, "direct-udp"),
                    Verdict::Untested => {
                        ProbeResult::untested(ProbeId::P5, "no-exit-baseline", evidence, millis, "direct-udp")
                    }
                }
            }
            Err(reason) => ProbeResult::untested(ProbeId::P5, reason, "stun=none", elapsed(started), "direct-udp"),
        }
    }

    // -- P6 ---------------------------------------------------------------

    fn p6(&self) -> ProbeResult {
        let started = Instant::now();
        let Some(settings) = system_proxy::read() else {
            return ProbeResult::untested(ProbeId::P6, "registry-unreadable", "", elapsed(started), "system");
        };
        let endpoint = le_core::audit::loopback_endpoint(&settings.server);
        let alive = endpoint.as_ref().map(|endpoint| {
            let mut parts = endpoint.rsplit(':');
            let port = parts.next().and_then(|port| port.parse::<u16>().ok());
            port.map(|port| {
                let host = parts.next().unwrap_or("127.0.0.1");
                let host = if host.eq_ignore_ascii_case("localhost") { "127.0.0.1" } else { host };
                resolve(host, port).map(|address| TcpStream::connect_timeout(&address, Duration::from_millis(400)).is_ok())
            })
            .flatten()
        }).flatten();
        let verdict = system_proxy_verdict(settings.enable, &settings.server, alive);
        let millis = elapsed(started);
        let evidence = format!(
            "enable={};server={};alive={};hive={}",
            settings.enable,
            if settings.server.is_empty() { "-" } else { &settings.server },
            alive.map(|value| value.to_string()).unwrap_or_else(|| "-".to_string()),
            settings.source
        );
        match verdict {
            Verdict::Pass => ProbeResult::pass(ProbeId::P6, evidence, millis, "system"),
            Verdict::Leak => {
                let reason = if endpoint.is_some() { "dead-loopback" } else { "mismatch" };
                ProbeResult::leak(ProbeId::P6, reason, evidence, millis, "system")
            }
            Verdict::Untested => ProbeResult::untested(ProbeId::P6, "non-loopback-proxy", evidence, millis, "system"),
        }
    }

    // -- P7 ---------------------------------------------------------------

    /// What P7 asks (T1.3, 2.3.1): does an AI domain resolve into the running core's fake-IP pool,
    /// right now, under the current compat switch. The pool comes from the config that core started
    /// with (`fake_pool`), so mihomo and the fork each judge their own range — `100.99.0.0/16` is
    /// CGNAT territory and is never a generic fake-IP rule. It never asks the resolver *who* answered
    /// — that is P3 — and it never pretends a real public answer is unmeasurable.
    ///
    /// 2.3.0 kept only the **first IPv4** address of each sample. In the field both sampled domains answered
    /// with IPv6 (`2607:6bc0::10`), so `resolved` stayed `None` and a clean reading was reported as
    /// `untested(resolve-failed)` while the evidence on the same line showed the addresses. The rule is now:
    /// any answer at all is a measurement; only a fake-IP answer is a leak; no answer anywhere is `untested`.
    fn p7(&self) -> ProbeResult {
        let started = Instant::now();
        let compat_on = self.settings.dns.agent_compat.enabled;
        let mut sample: Vec<String> = Vec::new();
        for domain in self.settings.dns.agent_compat.effective_domains() {
            let bare = domain.trim_start_matches("+.").trim_start_matches("*.");
            if bare.contains('.') && !sample.iter().any(|item| item == bare) {
                sample.push(bare.to_string());
            }
            if sample.len() >= 2 {
                break;
            }
        }
        if sample.is_empty() {
            return ProbeResult::untested(ProbeId::P7, "no-domain", "", elapsed(started), "system");
        }
        let mut readings: Vec<String> = Vec::new();
        let mut answered = false;
        // The first fake-IP answer anywhere in the sample: one is enough to prove the leak.
        let mut fake: Option<String> = None;
        // v5.1: the first answer from *another* tunnel's pool (`198.18.0.0/15` while we run the fork).
        let mut foreign: Option<String> = None;
        for domain in &sample {
            match (domain.as_str(), 443).to_socket_addrs() {
                Ok(addrs) => {
                    let addresses: Vec<IpAddr> = addrs.take(2).map(|address| address.ip()).collect();
                    if addresses.is_empty() {
                        readings.push(format!("{domain}=empty"));
                        continue;
                    }
                    answered = true;
                    let shown: Vec<String> = addresses.iter().map(ToString::to_string).collect();
                    readings.push(format!("{domain}={}", shown.join(",")));
                    for address in &addresses {
                        // Both families: the fork core also answers from its IPv6 fake-IP pool.
                        let text = address.to_string();
                        if fake.is_none() && self.fake_pool.contains(&text) {
                            fake = Some(text.clone());
                        }
                        if foreign.is_none() {
                            foreign = le_core::audit::foreign_fake_ip(Some(&text), &self.fake_pool);
                        }
                    }
                }
                Err(err) => readings.push(format!("{domain}=resolve:{}", token_of(&err.to_string()))),
            }
        }
        let verdict =
            le_core::audit::p7_verdict_for_with_foreign(answered, fake.as_deref(), foreign.as_deref(), &self.fake_pool);
        let millis = elapsed(started);
        let evidence = p7_evidence(
            self.core,
            &self.fake_pool,
            compat_on,
            &readings,
            fake.as_deref(),
            foreign.as_deref(),
        );
        match verdict {
            Verdict::Pass => ProbeResult::pass(ProbeId::P7, evidence, millis, "system"),
            Verdict::Leak => ProbeResult::leak(
                ProbeId::P7,
                if foreign.is_some() {
                    // A foreign pool answering cannot be fixed by the compat switch; the word says who did it.
                    "foreign-fake-ip"
                } else if compat_on {
                    "fake-ip-answered"
                } else {
                    "compat-off"
                },
                evidence,
                millis,
                "system",
            ),
            Verdict::Untested => ProbeResult::untested(ProbeId::P7, "resolve-failed", evidence, millis, "system"),
        }
    }
}

impl<'a> Probes<'a> {
    /// Run all seven in order, with one retry for a probe that could only say "untested".
    fn run_all(
        &self,
        id: u64,
        trigger: &str,
        audit: &mut AuditStatus,
        progress: &dyn Fn(&AuditStatus),
    ) -> AuditReport {
        let started = Instant::now();
        let mut report = AuditReport {
            id,
            trigger: trigger.to_string(),
            started_at: local_stamp(),
            ..Default::default()
        };
        self.watcher.write_line(&report.start_line()).ok();

        let mut results: Vec<ProbeResult> = Vec::new();
        for (index, probe) in ProbeId::ALL.iter().enumerate() {
            audit.message = format!("probe {}/{} {}", index + 1, ProbeId::ALL.len(), probe.id());
            progress(audit);
            let mut result = self.run_one(*probe, &results);
            let mut attempt = 0;
            while result.verdict == Verdict::Untested && attempt < self.retry {
                attempt += 1;
                self.watcher
                    .write_line(&format!("audit-retry id={id} probe={} attempt={attempt}", probe.id()))
                    .ok();
                result = self.run_one(*probe, &results);
            }
            self.watcher.write_line(&result.log_line(id)).ok();
            results.push(result);
        }

        report.tier = Some(AuditTier::from_results(&results));
        report.exit_ip = results
            .iter()
            .find(|probe| probe.probe == ProbeId::P1)
            .map(|probe| extract(&probe.evidence, "sources="))
            .unwrap_or_default();
        if let Some(p1) = results.iter().find(|probe| probe.probe == ProbeId::P1) {
            report.exit_sources = reading(p1, "sources");
            report.exit_country = reading(p1, "country");
        }
        report.probes = results;
        report.finished_at = local_stamp();
        report.message = describe(report.tier, &report.probes);
        self.watcher.write_line(&report.done_line()).ok();
        let _ = started;
        report
    }

    fn run_one(&self, probe: ProbeId, previous: &[ProbeResult]) -> ProbeResult {
        let exit_ip = previous
            .iter()
            .find(|item| item.probe == ProbeId::P1)
            .map(|item| reading(item, "ip"))
            .unwrap_or_default();
        let exit_country = previous
            .iter()
            .find(|item| item.probe == ProbeId::P1)
            .map(|item| reading(item, "country"))
            .unwrap_or_default();
        match probe {
            ProbeId::P1 => self.p1(),
            ProbeId::P2 => self.p2(),
            ProbeId::P3 => self.p3(),
            ProbeId::P4 => self.p4(&exit_country),
            ProbeId::P5 => self.p5(&exit_ip),
            ProbeId::P6 => self.p6(),
            ProbeId::P7 => self.p7(),
        }
    }
}

/// `tier` as one sentence for `status.json`.
pub fn describe(tier: Option<AuditTier>, probes: &[ProbeResult]) -> String {
    let leaks = probes.iter().filter(|probe| probe.verdict == Verdict::Leak).count();
    let untested = probes.iter().filter(|probe| probe.verdict == Verdict::Untested).count();
    match tier {
        Some(AuditTier::Passed) => "all seven probes passed".to_string(),
        Some(AuditTier::PassedWithUntested) => format!("{untested} probe(s) could not be measured"),
        Some(AuditTier::LeakFound) => format!("{leaks} leak(s) found"),
        Some(AuditTier::UpstreamDown) => "the upstream never answered".to_string(),
        None => "no result".to_string(),
    }
}

// ---------------------------------------------------------------------------
// readings: the evidence string is `k=v;k=v`, so a value can always be read back
// ---------------------------------------------------------------------------

fn reading(probe: &ProbeResult, key: &str) -> String {
    for part in probe.evidence.split(';') {
        if let Some((name, value)) = part.split_once('=') {
            if name == key {
                return value.to_string();
            }
        }
    }
    String::new()
}

fn extract(evidence: &str, _key: &str) -> String {
    // `sources=ip-api.com:1.2.3.4/SG;ipify:1.2.3.4/-` → the address of the first answered source.
    for part in evidence.split(';') {
        if let Some((name, value)) = part.split_once('=') {
            if name == "sources" {
                for entry in value.split(";") {
                    if let Some((_, rest)) = entry.split_once(':') {
                        if let Some((ip, _)) = rest.split_once('/') {
                            return ip.to_string();
                        }
                    }
                }
            }
        }
    }
    String::new()
}

fn readings(sources: &[ExitSource], failures: &[String]) -> String {
    let joined: Vec<String> = sources
        .iter()
        .map(|source| {
            format!(
                "{}:{}/{}",
                source.name,
                if source.ip.is_empty() { "-" } else { &source.ip },
                if source.country.is_empty() { "-" } else { &source.country }
            )
        })
        .collect();
    let mut evidence = format!(
        "sources={}",
        if joined.is_empty() { "none".to_string() } else { joined.join(";") }
    );
    if let Some(first) = sources.first() {
        evidence.push_str(&format!(";ip={};country={}", first.ip, first.country));
    }
    if !failures.is_empty() {
        evidence.push_str(&format!(";failed={}", join(failures, ",")));
    }
    tidy(evidence)
}

fn join(items: &[String], separator: &str) -> String {
    if items.is_empty() {
        "-".to_string()
    } else {
        items.join(separator)
    }
}

fn short(text: &str) -> String {
    let clipped: String = text.chars().take(40).collect();
    tidy(clipped)
}

/// A structured failure token for evidence (T1.5): punctuation folded to `-`, never clipped mid-word.
fn token_of(text: &str) -> String {
    let clipped: String = text.chars().take(24).collect();
    let mut out = String::with_capacity(clipped.len());
    let mut last_dash = false;
    for ch in clipped.chars() {
        if ch.is_ascii_alphanumeric() {
            out.push(ch);
            last_dash = false;
        } else if !last_dash {
            out.push('-');
            last_dash = true;
        }
    }
    out.trim_matches('-').to_string()
}

fn tidy(value: String) -> String {
    value.replace([' ', '\r', '\n'], "_")
}

fn elapsed(started: Instant) -> u64 {
    started.elapsed().as_millis().min(u128::from(u64::MAX)) as u64
}

// ---------------------------------------------------------------------------
// P4's region, from the one place a plain HTTP key site still exposes it: the redirect
// ---------------------------------------------------------------------------

/// `http://www.google.com.hk/…` → `HK`; `http://www.google.co.jp/…` → `JP`; anything else → `None`.
pub fn region_from_location(location: &str) -> Option<String> {
    let host = location
        .split("://")
        .last()?
        .split('/')
        .next()?
        .split(':')
        .next()?
        .trim()
        .to_ascii_lowercase();
    let host = host.strip_prefix("www.").unwrap_or(&host);
    if host.is_empty() {
        return None;
    }
    // A bare `google.com` says "no country redirect happened", which is not a reading.
    let parts: Vec<&str> = host.split('.').collect();
    if parts.len() < 3 {
        return None;
    }
    let last = *parts.last()?;
    // `.uk` is two letters but not an ISO code; the exit-IP sources answer `GB`, so it must not become `UK`.
    if last == "uk" {
        return Some("GB".to_string());
    }
    if last.len() == 2 {
        return Some(last.to_ascii_uppercase());
    }
    None
}

/// Cloudflare's `cdn-cgi/trace` answer is `key=value` lines; `loc=SG` is the country the site saw.
pub fn region_from_trace(body: &str) -> Option<String> {
    for line in body.lines() {
        if let Some(value) = line.trim().strip_prefix("loc=") {
            let code = value.trim().to_ascii_uppercase();
            if code.len() == 2 && code.chars().all(|c| c.is_ascii_alphabetic()) {
                return Some(code);
            }
        }
    }
    None
}

/// `ipinfo.io/country` answers a bare two-letter code (`SG\n`). Anything else is not a reading.
pub fn region_from_country_body(body: &str) -> Option<String> {
    let code = body.trim().to_ascii_uppercase();
    if code.len() == 2 && code.chars().all(|c| c.is_ascii_alphabetic()) {
        Some(code)
    } else {
        None
    }
}

// ---------------------------------------------------------------------------
// P5: a real STUN binding request — the address a WebRTC peer would see
// ---------------------------------------------------------------------------

const STUN_SERVER: &str = "stun.l.google.com:19302";
const STUN_MAGIC: [u8; 4] = [0x21, 0x12, 0xA4, 0x42];

fn stun_public_address(timeout: &Duration) -> Result<Vec<String>, String> {
    let Ok(addrs) = STUN_SERVER.to_socket_addrs() else {
        return Err("stun-unresolvable".to_string());
    };
    let socket = UdpSocket::bind("0.0.0.0:0").map_err(|_| "udp-bind-failed".to_string())?;
    socket.set_read_timeout(Some(*timeout)).map_err(|_| "udp-timeout-set-failed".to_string())?;
    // A binding request: type 0x0001, length 0, the fixed magic cookie and a random transaction id.
    let mut request = Vec::with_capacity(20);
    request.extend_from_slice(&[0x00, 0x01, 0x00, 0x00]);
    request.extend_from_slice(&STUN_MAGIC);
    let transaction: [u8; 12] = [0x4c, 0x45, 0x41, 0x55, 0x44, 0x49, 0x54, 0x32, 0x30, 0x32, 0x36, 0x01];
    request.extend_from_slice(&transaction);

    let mut last_error = "stun-no-answer".to_string();
    for address in addrs.take(2) {
        if socket.send_to(&request, address).is_err() {
            last_error = "stun-send-failed".to_string();
            continue;
        }
        let mut buffer = [0u8; 512];
        match socket.recv_from(&mut buffer) {
            Ok((len, _)) => match parse_stun(&buffer[..len]) {
                Some(address) => return Ok(vec![address]),
                None => last_error = "stun-unparsed".to_string(),
            },
            Err(_) => last_error = "stun-timeout".to_string(),
        }
    }
    Err(last_error)
}

/// Pull `XOR-MAPPED-ADDRESS` (or a plain `MAPPED-ADDRESS`) out of a binding success response.
pub fn parse_stun(packet: &[u8]) -> Option<String> {
    if packet.len() < 20 || packet[0..2] != [0x01, 0x01] || packet[4..8] != STUN_MAGIC {
        return None;
    }
    let mut offset = 20;
    while offset + 4 <= packet.len() {
        let kind = u16::from_be_bytes([packet[offset], packet[offset + 1]]);
        let length = u16::from_be_bytes([packet[offset + 2], packet[offset + 3]]) as usize;
        let body = offset + 4;
        if body + length > packet.len() {
            return None;
        }
        let value = &packet[body..body + length];
        if kind == 0x0020 && value.len() >= 8 && value[1] == 0x01 {
            let port = u16::from_be_bytes([value[2], value[3]]) ^ 0x2112;
            let ip = [
                value[4] ^ STUN_MAGIC[0],
                value[5] ^ STUN_MAGIC[1],
                value[6] ^ STUN_MAGIC[2],
                value[7] ^ STUN_MAGIC[3],
            ];
            let _ = port;
            return Some(format!("{}.{}.{}.{}", ip[0], ip[1], ip[2], ip[3]));
        }
        if kind == 0x0001 && value.len() >= 8 && value[1] == 0x01 {
            return Some(format!("{}.{}.{}.{}", value[4], value[5], value[6], value[7]));
        }
        offset = body + length + ((4 - length % 4) % 4);
    }
    None
}

// ---------------------------------------------------------------------------
// the runtime: waiting, triggers, debounce, patch bookkeeping
// ---------------------------------------------------------------------------

/// What the caller compares to decide a re-check is due (S5): the upstream endpoint, the preset and the
/// physical egress. An exit-address change is noticed by the next check itself, not by this fingerprint.
pub fn fingerprint(status: &StatusSnapshot) -> String {
    format!(
        "{}|{}|{}|{}",
        status.active_upstream.trim(),
        status.preset.trim(),
        status.outbound_interface.trim(),
        status.upstream
    )
}

/// A request dropped by the window (manual check or a consented patch).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct RequestFile {
    /// `j4.1` | `j4.2` | `j4.3` | `j4.4` for a patch, empty for a check.
    pub item: String,
    pub requested_by: String,
    pub requested_at: String,
    /// Free text from the window, kept for the log so a consent is recoverable.
    pub note: String,
}

/// Take and delete a request file. A half-written file is consumed and treated as "no request" — the caller
/// logs the miss rather than acting on garbage.
pub fn take_request(path: &std::path::Path, watcher: &RotatingLogger) -> Option<RequestFile> {
    let text = read_text(path)?;
    let _ = fs::remove_file(path);
    match serde_json::from_str::<RequestFile>(&text) {
        Ok(request) => Some(request),
        Err(err) => {
            watcher.write_line(&format!("audit-request unreadable: {err}")).ok();
            None
        }
    }
}

/// What the startup gate decided.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Startup {
    /// Stop was requested while waiting.
    Stop,
    /// Audit disabled: the pre-2.3 flow starts the core right away.
    Proceed,
    /// Stay in standby; the heartbeat keeps the audit alive.
    Standby,
}

/// The startup posture after a report.
///
/// R4.2: the default posture is to stay out of the way — this is not "stand by *because* all seven passed",
/// an unresolved leak stands by too and waits for a consented patch. J6 with the v6 gate: `auto_patch` may
/// only take over when the takeover can actually clear the leak; a v4-only tunnel re-checks the same P2 leak
/// and rolls back (2.3.1 field, 07:43), so it never runs unattended. Pure, so the gate is testable without a
/// run.
fn startup_after(
    tier: Option<AuditTier>,
    status: &le_core::audit::AuditStatus,
    settings: &LocalEgressConfig,
) -> Startup {
    if settings.audit.stands_by_default() {
        return Startup::Standby;
    }
    if tier == Some(AuditTier::Passed) {
        return Startup::Proceed;
    }
    if settings.audit.auto_patch && status.patchable_when(settings.ip.ipv6).contains(&"j4.1") {
        return Startup::Proceed;
    }
    Startup::Standby
}

pub struct AuditRuntime {
    pub status: AuditStatus,
    next_id: u64,
    /// When the current report was finished; drives M3's expiry and S6's debounce.
    last_finished: Option<Instant>,
    fingerprint: String,
    ready_checked_at: Option<Instant>,
    ready_last: Option<Ready>,
    waiting_since: Option<Instant>,
    pub patching: bool,
    pub patch_item: String,
    /// T3.2: leaks seen before, keyed by fingerprint. Loaded from `data/known-leaks.json` at startup and kept
    /// current after every report, so "first seen" survives a restart.
    known: Vec<KnownLeak>,
    known_path: Option<std::path::PathBuf>,
    /// T2.4: set when the traffic path changed under the last report (a recovery took over); the next tick
    /// re-checks even if the S5 fingerprint and the M3 age both say "nothing to do".
    recheck_due: bool,
    /// G1: the core the supervisor is running now. Updated on every heartbeat and after a core switch,
    /// so a P7 line never wears the boot-time core after the core changed.
    core: CoreKind,
}

impl Default for AuditRuntime {
    fn default() -> Self {
        Self {
            status: AuditStatus::default(),
            next_id: 1,
            last_finished: None,
            fingerprint: String::new(),
            ready_checked_at: None,
            ready_last: None,
            waiting_since: None,
            patching: false,
            patch_item: String::new(),
            known: Vec::new(),
            known_path: None,
            recheck_due: false,
            core: CoreKind::Mihomo,
        }
    }
}

impl AuditRuntime {
    pub fn new() -> Self {
        Self::default()
    }

    /// G1: point the runtime at the core the service is actually running. Called at boot, before every
    /// heartbeat check and after a successful core switch or rollback, so the P7 label follows the core
    /// instead of the boot-time `settings.core` cache.
    pub fn set_core(&mut self, core: CoreKind) {
        self.core = core;
    }

    /// Copy the audit block into the snapshot the service is about to publish.
    pub fn mirror(&self, snapshot: &mut StatusSnapshot) {
        snapshot.audit = self.status.clone();
    }

    /// T3.2: point the runtime at the persisted leak book and load it. Called once, before the first check.
    pub fn load_known(&mut self, path: std::path::PathBuf) {
        if let Some(text) = read_text(&path) {
            if let Ok(list) = serde_json::from_str::<Vec<KnownLeak>>(&text) {
                self.known = list;
            }
        }
        self.known_path = Some(path);
        self.status.known_leaks = self.known.clone();
    }

    /// T3.2: fold a finished report's leaks into the book and persist it. A fingerprint seen for the first time
    /// takes the report's own stamp; a repeat keeps the original `first_seen`.
    fn record_known(&mut self, report: &AuditReport, watcher: &RotatingLogger) {
        let stamp = if report.finished_at.trim().is_empty() { local_stamp() } else { report.finished_at.clone() };
        let mut fresh: Vec<String> = Vec::new();
        for probe in report.probes.iter().filter(|probe| probe.verdict == Verdict::Leak) {
            let fingerprint = KnownLeak::fingerprint_of(probe);
            if self.known.iter().any(|known| known.fingerprint == fingerprint) {
                continue;
            }
            self.known.push(KnownLeak::of(probe, &stamp));
            fresh.push(fingerprint);
        }
        self.status.known_leaks = self.known.clone();
        if fresh.is_empty() {
            return;
        }
        // One line per newly recorded leak: the log is where "this is new, not the daily repeat" is provable.
        for fingerprint in &fresh {
            watcher
                .write_line(&format!("audit-leak-known first-seen={stamp} fingerprint={}", tidy(fingerprint.clone())))
                .ok();
        }
        let Some(path) = self.known_path.clone() else { return };
        match serde_json::to_vec_pretty(&self.known) {
            Ok(bytes) => {
                if let Err(err) = le_core::fsx::atomic_write(&path, &bytes) {
                    watcher.write_line(&format!("audit-leak-known write-failed={}", tidy(err.to_string()))).ok();
                }
            }
            Err(err) => {
                watcher.write_line(&format!("audit-leak-known encode-failed={}", tidy(err.to_string()))).ok();
            }
        }
    }

    /// Remember the upstream the last report was measured against (S5's baseline).
    pub fn set_fingerprint(&mut self, value: &str) {
        self.fingerprint = value.to_string();
    }

    /// S1–S3 + the first check. Called once, before any core is spawned.
    pub fn wait_then_check(
        &mut self,
        settings: &LocalEgressConfig,
        watcher: &RotatingLogger,
        stop: &std::sync::atomic::AtomicBool,
        publish: &dyn Fn(&AuditStatus),
    ) -> Startup {
        if !settings.audit.is_enabled() {
            self.status.state.clear();
            self.status.last = None;
            return Startup::Proceed;
        }
        self.enter(AuditState::Checking, "service-start", watcher);
        self.status.phase = "waiting-upstream".to_string();
        self.status.message = "waiting for the upstream".to_string();
        self.waiting_since = Some(Instant::now());
        publish(&self.status);

        let deadline = Instant::now() + Duration::from_secs(settings.audit.wait_seconds);
        let mut last: Option<Ready> = None;
        loop {
            if stop.load(std::sync::atomic::Ordering::SeqCst) {
                return Startup::Stop;
            }
            if let Some(finished) = self.waiting_since {
                self.status.waiting_seconds = finished.elapsed().as_secs();
            }
            let ready = upstream_ready(settings);
            if ready.ready {
                watcher
                    .write_line(&format!("audit-ready evidence={}", ready.evidence))
                    .ok();
                break;
            }
            self.status.message = format!("waiting for the upstream ({})", ready.reason);
            if last.as_ref().map(|item| item.reason.as_str()) != Some(ready.reason.as_str()) {
                watcher
                    .write_line(&format!(
                        "audit-wait reason={} evidence={}",
                        ready.reason, ready.evidence
                    ))
                    .ok();
            }
            last = Some(ready);
            if Instant::now() >= deadline {
                self.status.waiting_seconds = settings.audit.wait_seconds;
                let reason = last.as_ref().map(|item| item.reason.clone()).unwrap_or_else(|| "no-upstream".to_string());
                self.enter(AuditState::UpstreamDown, "wait-timeout", watcher);
                self.status.phase = "idle".to_string();
                self.status.message = format!("upstream unavailable: {reason}");
                publish(&self.status);
                return Startup::Standby;
            }
            publish(&self.status);
            // The nap is bounded by what is left of the window, and sliced so a stop is noticed within a
            // heartbeat rather than up to three seconds late.
            let remaining = deadline.saturating_duration_since(Instant::now());
            let mut left = Duration::from_secs(3).min(remaining);
            while !left.is_zero() {
                if stop.load(std::sync::atomic::Ordering::SeqCst) {
                    return Startup::Stop;
                }
                let slice = left.min(Duration::from_millis(100));
                std::thread::sleep(slice);
                left -= slice;
            }
        }

        self.status.waiting_seconds = 0;
        self.status.phase = "probing".to_string();
        publish(&self.status);
        self.run(settings, watcher, "service-start", publish);

        let tier = self.status.tier();
        startup_after(tier, &self.status, settings)
    }

    /// One heartbeat: manual request, patch request, upstream watch, expiry, debounce.
    ///
    /// `fingerprint_now` is [`fingerprint`] of the snapshot the supervisor just observed; the audit never
    /// reads the snapshot itself, so it cannot disagree with the line the window shows.
    pub fn tick(
        &mut self,
        paths: &AppPaths,
        settings: &LocalEgressConfig,
        watcher: &RotatingLogger,
        fingerprint_now: &str,
        publish: &dyn Fn(&AuditStatus),
    ) {
        if !settings.audit.is_enabled() {
            return;
        }
        if !self.status.is_active() {
            self.enter_initial(AuditState::Checking, "service-start", watcher);
        }

        // A manual check is never debounced (S6), and an expired report is re-run rather than left gold (M3).
        if let Some(request) = take_request(&paths.audit_request_file(), watcher) {
            watcher
                .write_line(&format!("audit-request by={} at={}", request.requested_by, request.requested_at))
                .ok();
            self.run(settings, watcher, "manual", publish);
            self.fingerprint = fingerprint_now.to_string();
            return;
        }

        self.status.expired = self.expired(settings);
        if self.patching {
            publish(&self.status);
            return;
        }

        // The upstream watch is cheap: a socket connect every few seconds, no request.
        let due = self
            .ready_checked_at
            .map(|at| at.elapsed() >= READY_POLL)
            .unwrap_or(true);
        if due {
            let alive = upstream_socket_alive(settings);
            self.ready_checked_at = Some(Instant::now());
            self.ready_last = Some(if alive {
                Ready::yes("socket-alive")
            } else {
                Ready::no("port-closed", "socket refused")
            });
        }
        let alive = self.ready_last.as_ref().map(|ready| ready.ready).unwrap_or(false);

        if !alive {
            if self.status.state_enum() != Some(AuditState::UpstreamDown) {
                self.transition(AuditEvent::UpstreamLost, "upstream-socket-closed", watcher);
                self.status.phase = "idle".to_string();
                self.status.message = "upstream unavailable: port-closed".to_string();
                publish(&self.status);
            }
            return;
        }

        if self.status.state_enum() == Some(AuditState::UpstreamDown) {
            // The upstream came back: the old table is not evidence for the new upstream (S5).
            self.transition(AuditEvent::UpstreamReady, "upstream-returned", watcher);
            self.run(settings, watcher, "upstream-change", publish);
            self.fingerprint = fingerprint_now.to_string();
            return;
        }

        let changed = !self.fingerprint.is_empty() && self.fingerprint != fingerprint_now;
        let expired = self.expired(settings);
        let due_for_change = changed && self.debounce_elapsed(settings);
        if expired || due_for_change || self.status.last.is_none() || self.recheck_due {
            let trigger = if self.recheck_due {
                "recovery"
            } else if expired {
                "expiry"
            } else {
                "upstream-change"
            };
            self.recheck_due = false;
            self.run(settings, watcher, trigger, publish);
            self.fingerprint = fingerprint_now.to_string();
        } else {
            publish(&self.status);
        }
    }

    /// T2.4: the traffic path changed (a recovery put a tunnel in front of everything), so the last report is
    /// no longer evidence about this machine. The next heartbeat re-runs the check rather than leaving a table
    /// measured on a different path standing.
    pub fn request_recheck(&mut self, why: &str, watcher: &RotatingLogger) {
        self.recheck_due = true;
        watcher
            .write_line(&format!("audit-recheck-due why={} state={}", tidy(why.to_string()), self.status.state))
            .ok();
    }

    fn debounce_elapsed(&self, settings: &LocalEgressConfig) -> bool {
        self.last_finished
            .map(|at| at.elapsed().as_secs() >= settings.audit.debounce_seconds)
            .unwrap_or(true)
    }

    /// M3/U8: a report older than the configured age must not wear fresh gold.
    pub fn expired(&self, settings: &LocalEgressConfig) -> bool {
        self.last_finished
            .map(|at| at.elapsed().as_secs() >= settings.audit.result_max_age_seconds)
            .unwrap_or(false)
    }

    /// Run one whole check and fold the verdict into the state machine.
    pub fn run(
        &mut self,
        settings: &LocalEgressConfig,
        watcher: &RotatingLogger,
        trigger: &str,
        publish: &dyn Fn(&AuditStatus),
    ) {
        let id = self.next_id;
        self.next_id += 1;
        self.transition(AuditEvent::CheckStarted, "check-started", watcher);
        self.status.phase = "probing".to_string();
        self.status.message = "checking".to_string();
        publish(&self.status);

        let probes = Probes {
            settings,
            watcher,
            timeout: Duration::from_millis(settings.audit.probe_timeout_ms),
            retry: settings.audit.probe_retry,
            sites: &settings.audit.sites,
            core: self.core,
            fake_pool: core_fake_ip_pool(self.core, settings),
        };
        let report = probes.run_all(id, trigger, &mut self.status, publish);

        let event = match report.tier {
            Some(AuditTier::Passed) => AuditEvent::AllPassed,
            Some(AuditTier::PassedWithUntested) => AuditEvent::PassedWithUntested,
            Some(AuditTier::LeakFound) => AuditEvent::LeaksFound,
            Some(AuditTier::UpstreamDown) | None => AuditEvent::WaitTimedOut,
        };
        self.status.phase = "idle".to_string();
        self.status.message = report.message.clone();
        self.status.last = Some(report.clone());
        self.record_known(&report, watcher);
        self.last_finished = Some(Instant::now());
        self.status.expired = false;
        self.transition(event, trigger, watcher);
        publish(&self.status);
    }

    /// J4: a consented patch begins. Logs `patch-enter` and moves the state to `patching`.
    pub fn patch_enter(&mut self, item: &str, by: &str, watcher: &RotatingLogger) {
        self.transition(AuditEvent::PatchApproved, "patch-approved", watcher);
        self.patching = true;
        self.patch_item = item.to_string();
        self.status.patch_item = item.to_string();
        self.status.phase = "patching".to_string();
        watcher.write_line(&format!("patch-enter item={item} by={by}")).ok();
    }

    /// The re-check after a patch. Returns true when the item's own probe no longer leaks.
    pub fn recheck_after_patch(
        &mut self,
        settings: &LocalEgressConfig,
        watcher: &RotatingLogger,
        target: ProbeId,
        publish: &dyn Fn(&AuditStatus),
    ) -> bool {
        let before = self.next_id;
        self.run(settings, watcher, "patch-recheck", publish);
        let _ = before;
        self.status
            .last
            .as_ref()
            .and_then(|report| report.probe(target))
            .map(|probe| probe.verdict != Verdict::Leak)
            .unwrap_or(false)
    }

    /// j4.8's re-check (K4.5): one full report after the kill, read back per item so the card can say
    /// `p2:pass,p5:leak,p7:untested` instead of one word for the whole machine. A probe that did not run at all
    /// reads `missing`, which is what the log should show rather than a borrowed verdict.
    pub fn recheck_after_kill(
        &mut self,
        settings: &LocalEgressConfig,
        watcher: &RotatingLogger,
        publish: &dyn Fn(&AuditStatus),
    ) -> String {
        self.run(settings, watcher, "kill-recheck", publish);
        let word = |target: ProbeId| -> String {
            self.status
                .last
                .as_ref()
                .and_then(|report| report.probe(target))
                .map(|probe| probe.verdict.as_str().to_string())
                .unwrap_or_else(|| "missing".to_string())
        };
        format!(
            "p2:{},p5:{},p7:{}",
            word(ProbeId::P2),
            word(ProbeId::P5),
            word(ProbeId::P7)
        )
    }

    /// Close a patch with its outcome (L10). `result` is `ok` / `rolled-back` / `rollback-failed` /
    /// `not-implemented` / `refused` (the request itself cannot be honoured on this machine).
    pub fn patch_finish(&mut self, item: &str, result: &str, note: &str, watcher: &RotatingLogger, recovered: bool) {
        watcher
            .write_line(&format!("patch-result item={item} result={result} note={}", tidy(note.to_string())))
            .ok();
        self.patching = false;
        self.patch_item.clear();
        self.status.patch_item.clear();
        self.status.patch_note = if note.is_empty() {
            format!("{item}:{result}")
        } else {
            format!("{item}:{result}:{}", tidy(note.to_string()))
        };
        self.status.phase = "idle".to_string();
        let event = if recovered {
            AuditEvent::PatchFinishedOk
        } else if result == "rollback-failed" {
            AuditEvent::PatchRollbackFailed
        } else {
            AuditEvent::PatchFinishedLeak
        };
        self.transition(event, "patch-finished", watcher);
        if !recovered && result != "ok" {
            self.status.message = format!("{item} could not clear the leak: {note}");
        }
    }

    /// The window asked for a patch the service must refuse (j4.2/j4.4 are proposals, not code yet).
    pub fn patch_refuse(&mut self, item: &str, reason: &str, watcher: &RotatingLogger) {
        self.patch_finish(item, "not-implemented", reason, watcher, false);
    }

    /// The request names a real item, but this machine cannot honour it — the v6 gate. Logged as `refused`,
    /// not as a failure of the mechanism: nothing was run, so nothing can have failed.
    pub fn patch_refused(&mut self, item: &str, reason: &str, watcher: &RotatingLogger) {
        self.patch_finish(item, "refused", reason, watcher, false);
    }

    fn enter(&mut self, state: AuditState, reason: &str, watcher: &RotatingLogger) {
        let from = self.status.state.clone();
        self.status.state = state.as_str().to_string();
        self.status.since = local_stamp();
        watcher
            .write_line(&format!(
                "audit-state from={} to={} reason={}",
                if from.is_empty() { "none" } else { &from },
                state.as_str(),
                reason
            ))
            .ok();
    }

    fn enter_initial(&mut self, state: AuditState, reason: &str, watcher: &RotatingLogger) {
        if self.status.state.is_empty() {
            self.enter(state, reason, watcher);
        }
    }

    fn transition(&mut self, event: AuditEvent, reason: &str, watcher: &RotatingLogger) {
        let Some(from) = self.status.state_enum() else {
            self.enter_initial(AuditState::Checking, reason, watcher);
            // The initial state itself may already be the answer (a check that started at boot).
            match event {
                AuditEvent::AllPassed | AuditEvent::PassedWithUntested => {
                    self.status.state = AuditState::Passed.as_str().to_string()
                }
                AuditEvent::LeaksFound => self.status.state = AuditState::LeakFound.as_str().to_string(),
                AuditEvent::WaitTimedOut | AuditEvent::UpstreamLost => {
                    self.status.state = AuditState::UpstreamDown.as_str().to_string()
                }
                _ => {}
            }
            self.status.since = local_stamp();
            return;
        };
        match le_core::audit::transition(from, event) {
            Some(to) => {
                self.status.state = to.as_str().to_string();
                if to != from {
                    self.status.since = local_stamp();
                }
                watcher
                    .write_line(&format!(
                        "audit-state from={} to={} reason={}",
                        from.as_str(),
                        to.as_str(),
                        reason
                    ))
                    .ok();
            }
            None => {
                watcher
                    .write_line(&format!(
                        "audit-state ignored from={} event={:?} reason={}",
                        from.as_str(),
                        event,
                        reason
                    ))
                    .ok();
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use le_core::status::StatusSnapshot;

    #[test]
    fn p7_pool_comes_from_the_config_the_current_core_starts_with() {
        let root = std::env::temp_dir().join(format!("le-p7-pool-{}", std::process::id()));
        let dir = root.join("bin").join("clash-rs");
        fs::create_dir_all(&dir).unwrap();
        let paths = AppPaths::from_root(&root);
        let mut cfg = LocalEgressConfig::default();
        cfg.core = le_core::config::CoreKind::ClashRs;
        let fallback = le_core::audit::fake_ip_pool(cfg.core, &cfg.dns.fake_ip_range);

        // No generated config: a lab root falls back to the core-kind default, never invents a pool.
        assert_eq!(fake_pool_for_paths(&paths, cfg.core, &cfg), fallback);

        fs::write(
            paths.generated_config_for(cfg.core),
            "dns:\n  enable: true\n  fake-ip-range: 100.99.0.1/16\n  fake-ip-range6: \"fd99:1234::1/64\"\n",
        )
        .unwrap();
        let pool = fake_pool_for_paths(&paths, cfg.core, &cfg);
        assert_eq!(pool.label(), "100.99.0.0/16,fd99:1234::/64");
        assert!(pool.contains("100.99.0.2"));
        assert!(pool.contains("fd99:1234::4"));
        assert!(!pool.contains("198.18.0.7"));

        // A config with no declared pool goes back to the default instead of widening the judgment.
        fs::write(paths.generated_config_for(cfg.core), "dns:\n  enable: true\n").unwrap();
        assert_eq!(fake_pool_for_paths(&paths, cfg.core, &cfg), fallback);

        // The mihomo core keeps its own pool even next to a fork config on disk.
        cfg.core = le_core::config::CoreKind::Mihomo;
        assert_eq!(fake_pool_for_paths(&paths, cfg.core, &cfg).label(), "198.18.0.0/15");
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn p7_evidence_follows_the_live_core_not_the_boot_settings_cache() {
        // G1: the real-machine fault at 2026-12-29 16:44 was "fork took over, yet the p7 line still said
        // core=mihomo;pool=198.18.0.0/15 while the sample was 100.99.0.34". `settings` here keeps the
        // boot-time mihomo core on purpose: only the live core may decide the label and the pool.
        let root = std::env::temp_dir().join(format!("le-g1-p7-{}", std::process::id()));
        let paths = AppPaths::from_root(&root);
        fs::create_dir_all(paths.core_dir(CoreKind::Mihomo)).unwrap();
        fs::create_dir_all(paths.core_dir(CoreKind::ClashRs)).unwrap();
        fs::write(
            paths.generated_config_for(CoreKind::Mihomo),
            "dns://n  enable: true\n  fake-ip-range: 198.18.0.1/16\n",
        )
        .unwrap();
        fs::write(
            paths.generated_config_for(CoreKind::ClashRs),
            "dns://n  enable: true\n  fake-ip-range: 100.99.0.1/16\n  fake-ip-range6: \"fd99:1234::1/64\"\n",
        )
        .unwrap();
        let mut cfg = LocalEgressConfig::default();
        // G1/H1: the boot-time cache is pinned to mihomo to reproduce the 16:44 fault (H1 makes fork the default).
        cfg.core = CoreKind::Mihomo;
        assert_eq!(cfg.core, CoreKind::Mihomo, "the boot-time cache stays mihomo");

        let mihomo = CoreKind::Mihomo;
        let fork = CoreKind::ClashRs;
        let pool_mihomo = fake_pool_for_paths(&paths, mihomo, &cfg);
        let pool_fork = fake_pool_for_paths(&paths, fork, &cfg);
        assert_eq!(pool_mihomo.label(), "198.18.0.0/15");
        assert_eq!(pool_fork.label(), "100.99.0.0/16,fd99:1234::/64");

        let before = p7_evidence(
            mihomo,
            &pool_mihomo,
            true,
            &["claude.ai=198.18.0.34".into()],
            Some("198.18.0.34"),
            None,
        );
        let after = p7_evidence(
            fork,
            &pool_fork,
            true,
            &["claude.ai=100.99.0.34".into()],
            Some("100.99.0.34"),
            None,
        );
        let line_before = ProbeResult::leak(ProbeId::P7, "fake-ip-answered", before.clone(), 12, "system").log_line(1);
        let line_after = ProbeResult::leak(ProbeId::P7, "fake-ip-answered", after.clone(), 12, "system").log_line(1);

        assert!(line_before.contains("core=mihomo;pool=198.18.0.0/15"), "{line_before}");
        assert!(line_after.contains("core=clash-rs;pool=100.99.0.0/16,fd99:1234::/64"), "{line_after}");
        assert!(line_after.contains("sample=claude.ai=100.99.0.34"), "{line_after}");
        assert_ne!(line_before, line_after);
        println!("SAMPLE {line_before}");
        println!("SAMPLE {line_after}");

        // The old behaviour, reconstructed: judging a fork sample with the boot-time mihomo pool.
        let stale = p7_evidence(
            cfg.core,
            &pool_mihomo,
            true,
            &["claude.ai=100.99.0.34".into()],
            None,
            None,
        );
        let stale_line = ProbeResult::pass(ProbeId::P7, stale, 12, "system").log_line(1);
        assert!(stale_line.contains("core=mihomo;pool=198.18.0.0/15"), "{stale_line}");
        assert!(stale_line.contains("sample=claude.ai=100.99.0.34"), "{stale_line}");
        assert_eq!(
            le_core::audit::p7_verdict_for(true, Some("100.99.0.34"), &pool_mihomo),
            Verdict::Pass,
            "the wrong pool is what let the fork sample pass"
        );
        assert_eq!(
            le_core::audit::p7_verdict_for(true, Some("100.99.0.34"), &pool_fork),
            Verdict::Leak,
            "the fork pool judges its own segment"
        );
        println!("SAMPLE {stale_line}");
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn the_fingerprint_moves_with_the_upstream_not_the_clock() {
        let mut status = StatusSnapshot::default();
        status.active_upstream = "socks5 127.0.0.1:11808".to_string();
        status.preset = "global".to_string();
        status.outbound_interface = "Ethernet".to_string();
        status.upstream = true;
        let first = fingerprint(&status);
        assert_eq!(first, fingerprint(&status));

        status.active_upstream = "socks5 127.0.0.1:7897".to_string();
        assert_ne!(first, fingerprint(&status));
    }

    #[test]
    fn a_country_redirect_is_the_only_region_a_plain_site_gives_up() {
        assert_eq!(region_from_location("http://www.google.com.hk/search?q=x"), Some("HK".to_string()));
        assert_eq!(region_from_location("http://www.google.co.jp/"), Some("JP".to_string()));
        assert_eq!(region_from_location("http://www.google.co.uk/"), Some("GB".to_string()));
        assert_eq!(region_from_location("http://www.google.com/"), None);
        assert_eq!(region_from_location(""), None);
    }

    #[test]
    fn region_echoes_are_read_verbatim_or_not_at_all() {
        // T1.2 samples: the exact bodies the two echo services answer (2026-12-29, through an SG exit).
        let trace = "fl=123abc\nh=www.cloudflare.com\nip=203.0.113.9\nts=1767000000.000\nvisit_scheme=https\nuag=x\ncolo=SIN\nsliver=none\nhttp=http/2\nloc=SG\ntls=TLSv1.3\nsni=plaintext\nwarp=off\ngateway=off\nrbi=off\nkex=X25519\n";
        assert_eq!(region_from_trace(trace), Some("SG".to_string()));
        assert_eq!(region_from_trace("fl=1\nloc="), None, "an empty loc is not a region");
        assert_eq!(region_from_trace("loc=SGP\n"), None, "three letters are not an ISO code");
        assert_eq!(region_from_trace("no keys here"), None);

        assert_eq!(region_from_country_body("SG\n"), Some("SG".to_string()));
        assert_eq!(region_from_country_body(" jp "), Some("JP".to_string()));
        assert_eq!(region_from_country_body(""), None);
        assert_eq!(region_from_country_body("<html>"), None);
    }

    #[test]
    fn a_finished_report_records_its_leaks_once_and_keeps_the_first_stamp() {
        // T3.2: the same leak reported twice keeps the first "seen" time; a new reading gets its own.
        let dir = std::env::temp_dir().join("le-t3-known-leaks");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("temp dir");
        let log = RotatingLogger::new(dir.join("watcher.log"), 10, 5);

        let mut runtime = AuditRuntime::new();
        runtime.load_known(dir.join("known-leaks.json"));

        let mut report = AuditReport {
            finished_at: "2026-12-29 06:17:00".to_string(),
            probes: vec![ProbeResult::leak(
                ProbeId::P5,
                "exit-mismatch",
                "public=1.2.3.4;exit=5.6.7.8",
                30,
                "direct-udp",
            )],
            ..AuditReport::default()
        };
        runtime.record_known(&report, &log);
        assert_eq!(runtime.status.known_leaks.len(), 1);
        assert_eq!(runtime.status.known_leaks[0].first_seen, "2026-12-29 06:17:00");

        report.finished_at = "2026-12-30 06:17:00".to_string();
        runtime.record_known(&report, &log);
        assert_eq!(runtime.status.known_leaks.len(), 1, "a repeat is not a new leak");
        assert_eq!(runtime.status.known_leaks[0].first_seen, "2026-12-29 06:17:00");

        // A different reading of the same probe is a new entry.
        report.probes.clear();
        report.probes.push(ProbeResult::leak(
            ProbeId::P5,
            "exit-mismatch",
            "public=1.2.3.9;exit=5.6.7.8",
            30,
            "direct-udp",
        ));
        runtime.record_known(&report, &log);
        assert_eq!(runtime.status.known_leaks.len(), 2);

        // The persisted file survives a restart: a fresh runtime reads the same first-seen stamps back.
        let mut restarted = AuditRuntime::new();
        restarted.load_known(dir.join("known-leaks.json"));
        assert_eq!(restarted.status.known_leaks, runtime.status.known_leaks);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn stun_xor_mapped_address_decodes() {
        // A minimal binding success: header + XOR-MAPPED-ADDRESS for 1.2.3.4:4242.
        let mut packet = vec![0x01, 0x01, 0x00, 0x0c];
        packet.extend_from_slice(&STUN_MAGIC);
        packet.extend_from_slice(&[0u8; 12]);
        packet.extend_from_slice(&[0x00, 0x20, 0x00, 0x08, 0x00, 0x01]);
        let port: u16 = 4242 ^ 0x2112;
        packet.extend_from_slice(&port.to_be_bytes());
        packet.extend_from_slice(&[
            1 ^ STUN_MAGIC[0],
            2 ^ STUN_MAGIC[1],
            3 ^ STUN_MAGIC[2],
            4 ^ STUN_MAGIC[3],
        ]);
        assert_eq!(parse_stun(&packet), Some("1.2.3.4".to_string()));
        assert_eq!(parse_stun(&packet[..10]), None);
    }

    #[test]
    fn readiness_refuses_a_missing_endpoint_instead_of_calling_it_ready() {
        let mut settings = LocalEgressConfig::default();
        settings.upstream.host = String::new();
        settings.upstream.port = 0;
        let ready = upstream_ready(&settings);
        assert!(!ready.ready);
        assert!(!ready.reason.is_empty());
    }

    #[test]
    fn describe_counts_the_leaks_and_the_silences() {
        let probes = vec![
            ProbeResult::leak(ProbeId::P2, "local", "", 1, "upstream-socks5"),
            ProbeResult::untested(ProbeId::P3, "owner", "", 1, "system"),
        ];
        assert_eq!(describe(Some(AuditTier::LeakFound), &probes), "1 leak(s) found");
        assert_eq!(describe(Some(AuditTier::PassedWithUntested), &probes), "1 probe(s) could not be measured");
        assert_eq!(describe(None, &probes), "no result");
    }

    #[test]
    fn evidence_reads_back_key_by_key() {
        let probe = ProbeResult::leak(ProbeId::P1, "inconsistent", "sources=a:1.2.3.4/SG;b:5.6.7.8/SG;ip=1.2.3.4;country=SG", 3, "x");
        assert_eq!(reading(&probe, "ip"), "1.2.3.4");
        assert_eq!(reading(&probe, "country"), "SG");
        assert_eq!(extract(&probe.evidence, "sources="), "1.2.3.4");
    }

    #[test]
    fn auto_patch_never_takes_over_a_leak_the_tunnel_cannot_carry() {
        // The v6 gate, service side: a P2-only report on a v4-only tunnel must not let auto_patch proceed.
        // 2.3.1 field, 07:43, is the evidence: that takeover rolled back after the same p2 leak.
        let mut settings = LocalEgressConfig::default();
        settings.audit.standby_default = Some(false);
        settings.audit.auto_patch = true;
        settings.ip.ipv6 = false;

        let v6_only = || AuditStatus {
            state: "leak-found".to_string(),
            last: Some(AuditReport {
                tier: Some(AuditTier::LeakFound),
                probes: vec![
                    ProbeResult::leak(ProbeId::P2, "local-prefix-echoed", "echo=x;local=y", 1, "direct-v6"),
                    ProbeResult::pass(ProbeId::P1, "", 1, "upstream-socks5"),
                ],
                ..AuditReport::default()
            }),
            ..AuditStatus::default()
        };
        assert_eq!(startup_after(Some(AuditTier::LeakFound), &v6_only(), &settings), Startup::Standby);

        // The same leak on a tunnel that carries v6 is the case j4.1 exists for.
        settings.ip.ipv6 = true;
        assert_eq!(startup_after(Some(AuditTier::LeakFound), &v6_only(), &settings), Startup::Proceed);

        // A dead proxy residue is j4.3's business, not j4.1's: auto_patch stays off the tunnel either way.
        settings.ip.ipv6 = false;
        let residue = AuditStatus {
            state: "leak-found".to_string(),
            last: Some(AuditReport {
                tier: Some(AuditTier::LeakFound),
                probes: vec![ProbeResult::leak(ProbeId::P6, "dead-loopback", "enable=1", 1, "system")],
                ..AuditReport::default()
            }),
            ..AuditStatus::default()
        };
        assert_eq!(startup_after(Some(AuditTier::LeakFound), &residue, &settings), Startup::Standby);

        // And a passing report proceeds as it always did.
        assert_eq!(startup_after(Some(AuditTier::Passed), &residue, &settings), Startup::Proceed);
    }

    #[test]
    fn a_refused_patch_says_refused_not_failed() {
        // The gate's log line: `result=refused`, and the reason survives in the status note. A proposal that is
        // not in this build stays `not-implemented` — the two must not be confused.
        let dir = std::env::temp_dir().join(format!(
            "le-patch-refused-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::SystemTime::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0)
        ));
        std::fs::create_dir_all(&dir).expect("dir");
        let log = RotatingLogger::new(dir.join("watcher.log"), 10, 5);
        let mut runtime = AuditRuntime::new();
        runtime.patch_refused("j4.1", "v6-not-carried: the tunnel does not carry IPv6", &log);
        runtime.patch_refuse("j4.2", "this mechanism is a proposal", &log);

        let text = std::fs::read_to_string(log.path()).unwrap_or_default();
        assert!(text.contains("patch-result item=j4.1 result=refused note=v6-not-carried"), "{text}");
        assert!(text.contains("patch-result item=j4.2 result=not-implemented"), "{text}");
        assert!(!runtime.patching, "a refused patch is closed, not left patching");
        assert!(runtime.status.patch_item.is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// L8's state line, as one line, with the from/to/reason triple the operations reader greps for.
    #[test]
    fn a_state_change_is_written_as_one_line() {
        let dir = std::env::temp_dir().join(format!(
            "le-audit-log-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::SystemTime::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0)
        ));
        std::fs::create_dir_all(&dir).expect("dir");
        let log = RotatingLogger::new(dir.join("watcher.log"), 10, 5);
        let mut runtime = AuditRuntime::new();
        runtime.enter(AuditState::Checking, "service-start", &log);
        runtime.enter(AuditState::UpstreamDown, "wait-timeout", &log);

        let text = std::fs::read_to_string(log.path()).unwrap_or_default();
        assert!(text.contains("audit-state from=none to=checking reason=service-start"), "{text}");
        assert!(
            text.contains("audit-state from=checking to=upstream-down reason=wait-timeout"),
            "{text}"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }
}
