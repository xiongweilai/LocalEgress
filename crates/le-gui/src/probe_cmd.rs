//! The two probe-shaped things the window offers: "what is my exit address" and "is this endpoint a
//! working proxy".
//!
//! Both are deliberately small. The address probe keeps a **30-minute negative cache** so a broken
//! upstream cannot turn a 2-second poll into a request loop against a third-party service, and the
//! endpoint test speaks just enough of SOCKS5 / HTTP to distinguish "a proxy answered" from "something
//! is listening".

use std::collections::HashMap;
use std::net::ToSocketAddrs;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use le_core::fsx::local_stamp;
use le_core::probe::{self, handshake_kind, Endpoint, IpProbe, NegativeCache, ProbeError};
use le_core::win::listeners::TcpListenerInfo;
use le_core::UpstreamKind;
use serde::Serialize;

/// A successful probe is reused for this long; "Refresh IP" bypasses it.
pub const POSITIVE_TTL: Duration = Duration::from_secs(60);
/// Every network step of an endpoint test is bounded by this.
pub const TEST_TIMEOUT: Duration = Duration::from_secs(3);
/// The shorter bound a detection sweep uses: a local proxy answers in single-digit milliseconds, a closed
/// port refuses at once, so waiting the full test timeout per candidate would only stall the list.
pub const HANDSHAKE_TIMEOUT: Duration = Duration::from_millis(400);
/// How many candidates a sweep actually dials. The listener table can hold hundreds of sockets, and the list
/// exists to offer a choice, not to audit the machine.
pub const PROBE_CANDIDATES_MAX: usize = 12;

pub const KEY_PROXY: &str = "proxy";
pub const KEY_DIRECT: &str = "direct";

/// Ports that a local proxy of any kind is commonly published on.
pub const PROXY_PORTS: [u16; 20] = [
    1080, 1081, 1086, 1087, 2080, 2081, 6152, 6153, 7890, 7891, 7892, 8080, 8086, 8888, 8889, 10808,
    10809, 10810, 11808, 20171,
];

/// Image names that mean "this listener is a proxy".
const PROXY_IMAGES: [&str; 12] = [
    "xray",
    "v2ray",
    "clash",
    "mihomo",
    "sing-box",
    "singbox",
    "verge",
    "nekoray",
    "hysteria",
    "tuic",
    "naive",
    "shadowsocks",
];

// ---------------------------------------------------------------------------
// exit addresses
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ProbeDto {
    pub proxy_ip: String,
    pub proxy_country: String,
    pub direct_ip: String,
    /// Why the proxy route has no address. Empty when it answered — a view can then print the reason next
    /// to the *failed* tile instead of leaving the previous IP standing there.
    pub proxy_error: String,
    /// Why the direct route has no address; see `proxy_error`.
    pub direct_error: String,
    /// `ok` | `partial` | `failed`.
    pub state: String,
    /// One sentence, reasons included; never a payload body.
    pub detail: String,
    pub checked_at: String,
    /// True when the answer came from the cache instead of the network.
    pub cached: bool,
}

struct Inner {
    last: Option<ProbeDto>,
    at: Option<Instant>,
    failures: NegativeCache,
    reasons: HashMap<String, String>,
}

/// Shared probe state, owned by the app and reached through `State`.
pub struct ProbeStore {
    inner: Mutex<Inner>,
}

impl Default for ProbeStore {
    fn default() -> Self {
        Self::new()
    }
}

impl ProbeStore {
    pub fn new() -> Self {
        Self {
            inner: Mutex::new(Inner {
                last: None,
                at: None,
                failures: NegativeCache::new(probe::NEGATIVE_TTL),
                reasons: HashMap::new(),
            }),
        }
    }

    /// The last answer, for a view that has just opened.
    pub fn snapshot(&self) -> Option<ProbeDto> {
        self.inner.lock().ok().and_then(|inner| inner.last.clone())
    }

    /// Real network pass: through the loopback SOCKS5 port for the exit address, direct for the other.
    /// A non-SOCKS5 upstream is reported as a named limitation, not as a silent failure.
    ///
    /// The two lookups deliberately ask different services: the exit address is whatever the upstream says,
    /// while the direct address has to come from a domestic endpoint that `GEOSITE,cn` / `GEOIP,CN` route
    /// around the tunnel. Asking `ip-api.com` for the "direct" address under `cn-direct` measured the proxy
    /// and printed its address in the direct tile.
    pub fn probe(&self, upstream_kind: &str, proxy_port: u16, force: bool) -> ProbeDto {
        let socks5 = upstream_kind.eq_ignore_ascii_case("socks5");
        self.probe_with(force, move |key| match key {
            KEY_PROXY if !socks5 => Err(ProbeError::Socks(
                "the upstream is HTTP; exit probing only speaks SOCKS5".to_string(),
            )),
            KEY_PROXY => {
                let proxy = probe::resolve("127.0.0.1", proxy_port)?;
                probe::fetch_via_socks5(proxy, &Endpoint::default(), probe::DEFAULT_TIMEOUT)
            }
            _ => probe::fetch_direct_any(&probe::domestic_endpoints(), probe::DEFAULT_TIMEOUT),
        })
    }

    /// The same logic with the network injected, so the cache can be tested without a socket.
    pub fn probe_with<F>(&self, force: bool, fetch: F) -> ProbeDto
    where
        F: Fn(&str) -> Result<IpProbe, ProbeError>,
    {
        let now = Instant::now();
        let mut inner = match self.inner.lock() {
            Ok(guard) => guard,
            Err(poisoned) => poisoned.into_inner(),
        };

        if !force {
            if let (Some(last), Some(at)) = (&inner.last, inner.at) {
                if last.state == "ok" && now.saturating_duration_since(at) < POSITIVE_TTL {
                    let mut cached = last.clone();
                    cached.cached = true;
                    return cached;
                }
            }
        } else {
            // The user asked explicitly: forget the failures as well, or the button would do nothing.
            inner.failures.clear(KEY_PROXY);
            inner.failures.clear(KEY_DIRECT);
        }

        let mut results: HashMap<&str, IpProbe> = HashMap::new();
        let mut errors: HashMap<&str, String> = HashMap::new();
        let mut reasons: Vec<String> = Vec::new();
        for (key, label) in [(KEY_PROXY, "proxy"), (KEY_DIRECT, "direct")] {
            if !force {
                if let Some(left) = inner.failures.remaining(key, now) {
                    let reason = inner
                        .reasons
                        .get(key)
                        .cloned()
                        .unwrap_or_else(|| "failed earlier".to_string());
                    reasons.push(format!(
                        "{label}: {reason} (retry in {} min)",
                        (left.as_secs() / 60).max(1)
                    ));
                    errors.insert(key, reason);
                    continue;
                }
            }
            match fetch(key) {
                Ok(value) => {
                    inner.failures.clear(key);
                    inner.reasons.remove(key);
                    results.insert(key, value);
                }
                Err(err) => {
                    let reason = err.to_string();
                    inner.failures.record(key, now);
                    inner.reasons.insert(key.to_string(), reason.clone());
                    reasons.push(format!("{label}: {reason}"));
                    errors.insert(key, reason);
                }
            }
        }

        let proxy = results.get(KEY_PROXY).cloned().unwrap_or_default();
        let direct = results.get(KEY_DIRECT).cloned().unwrap_or_default();
        let state = match (proxy.is_empty(), direct.is_empty()) {
            (false, false) => "ok",
            (true, false) | (false, true) => "partial",
            (true, true) => "failed",
        };
        let detail = if reasons.is_empty() {
            "both probes answered".to_string()
        } else {
            reasons.join("；")
        };
        let dto = ProbeDto {
            proxy_ip: proxy.ip,
            proxy_country: proxy.country,
            direct_ip: direct.ip,
            proxy_error: errors.get(KEY_PROXY).cloned().unwrap_or_default(),
            direct_error: errors.get(KEY_DIRECT).cloned().unwrap_or_default(),
            state: state.to_string(),
            detail,
            checked_at: local_stamp(),
            cached: false,
        };
        inner.last = Some(dto.clone());
        inner.at = Some(now);
        dto
    }
}

// ---------------------------------------------------------------------------
// local proxy detection
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LocalProxyDto {
    pub port: u16,
    pub address: String,
    pub process: String,
    pub pid: u32,
    /// `proxy` when the image looks like a proxy, `port` when only the port is interesting.
    pub kind: &'static str,
    pub loopback: bool,
    /// `socks5` | `http` once a handshake answered, empty when none did.
    pub proto: String,
    /// Round-trip of that handshake in milliseconds; 0 when nothing answered.
    pub latency_ms: u64,
    /// True only for a real SOCKS5 greeting or HTTP `CONNECT` reply — an open port alone is not a proxy.
    pub ok: bool,
}

/// Keep the listeners worth showing: a well-known proxy port, or a proxy image, on loopback.
pub fn classify_local_proxies(table: &[TcpListenerInfo]) -> Vec<LocalProxyDto> {
    let mut out: Vec<LocalProxyDto> = table
        .iter()
        .filter(|item| item.address == "127.0.0.1" || item.address == "::1" || item.address == "0.0.0.0" || item.address == "::")
        .filter_map(|item| {
            let process = item.process.clone().unwrap_or_default();
            let known_port = PROXY_PORTS.contains(&item.port);
            let proxy_image = looks_like_proxy(&process);
            if !known_port && !proxy_image {
                return None;
            }
            Some(LocalProxyDto {
                port: item.port,
                address: item.address.clone(),
                process,
                pid: item.pid,
                kind: if proxy_image { "proxy" } else { "port" },
                loopback: item.address.starts_with("127.") || item.address == "::1",
                proto: String::new(),
                latency_ms: 0,
                ok: false,
            })
        })
        .collect();
    // One row per port: a proxy that binds both stacks must not appear twice.
    out.sort_by(|left, right| {
        right
            .loopback
            .cmp(&left.loopback)
            .then_with(|| left.port.cmp(&right.port))
    });
    out.dedup_by(|left, right| left.port == right.port);
    out.sort_by(|left, right| {
        let pinned = |port: u16| le_core::win::listeners::PINNED_PORTS.contains(&port);
        pinned(right.port)
            .cmp(&pinned(left.port))
            .then_with(|| left.port.cmp(&right.port))
    });
    out
}

/// Classify, then **prove** each candidate: an open port is not a proxy until a SOCKS5 greeting or an HTTP
/// `CONNECT` reply comes back. The handshake is also the measurement — its round-trip is what the row shows,
/// so "this one answers in 3 ms" is evidence rather than a guess.
///
/// The dials run in parallel under one short deadline: a dozen candidates that each waited the full endpoint
/// test would freeze the view for seconds.
pub fn probe_local_proxies(table: &[TcpListenerInfo]) -> Vec<LocalProxyDto> {
    let mut rows = classify_local_proxies(table);
    let probe_count = rows.len().min(PROBE_CANDIDATES_MAX);
    let outcomes: Vec<(String, u64, bool)> = std::thread::scope(|scope| {
        let handles: Vec<_> = rows[..probe_count]
            .iter()
            .map(|row| scope.spawn(move || handshake(&row.address, row.port)))
            .collect();
        handles
            .into_iter()
            .map(|handle| handle.join().unwrap_or_default())
            .collect()
    });
    for (row, (proto, latency, ok)) in rows.iter_mut().zip(outcomes) {
        row.proto = proto;
        row.latency_ms = latency;
        row.ok = ok;
    }
    rows
}

/// Try SOCKS5 first (what the upstream usually speaks), then HTTP. Returns `(proto, latency_ms, ok)`.
fn handshake(address: &str, port: u16) -> (String, u64, bool) {
    // A wildcard row is reachable through loopback; dialling `0.0.0.0` is not a destination.
    let host = match address {
        "0.0.0.0" | "::" | "" => "127.0.0.1",
        other => other,
    };
    for proto in ["socks5", "http"] {
        let started = Instant::now();
        let answered = test_endpoint_with(proto, host, port, HANDSHAKE_TIMEOUT)
            .map(|report| report.ok)
            .unwrap_or(false);
        if answered {
            return (proto.to_string(), elapsed_millis(started), true);
        }
    }
    (String::new(), 0, false)
}

fn looks_like_proxy(process: &str) -> bool {
    let lowered = process.to_ascii_lowercase();
    PROXY_IMAGES.iter().any(|name| lowered.contains(name))
}

// ---------------------------------------------------------------------------
// endpoint test
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct EndpointTestDto {
    pub ok: bool,
    pub millis: u64,
    /// What answered, e.g. `SOCKS5 no-auth` or `HTTP 200`.
    pub detail: String,
}

/// Connect to `host:port` and prove the protocol answers. `socks5` performs the greeting and a CONNECT;
/// `http` sends a `CONNECT` and accepts any status line as proof of an HTTP proxy.
pub fn test_endpoint(kind: &str, host: &str, port: u16) -> Result<EndpointTestDto, String> {
    test_endpoint_with(kind, host, port, TEST_TIMEOUT)
}

/// The same test under a caller-chosen deadline — the detection sweep uses a much shorter one.
fn test_endpoint_with(
    kind: &str,
    host: &str,
    port: u16,
    timeout: Duration,
) -> Result<EndpointTestDto, String> {
    let kind = kind.trim().to_ascii_lowercase();
    let upstream_kind = match kind.as_str() {
        "http" => UpstreamKind::Http,
        "socks5" => UpstreamKind::Socks5,
        _ => return Err("protocol must be socks5 or http".to_string()),
    };
    if port == 0 {
        return Err("port must be between 1 and 65535".to_string());
    }
    let host = host.trim();
    if host.is_empty() {
        return Err("address must not be empty".to_string());
    }
    let answer = handshake_kind(upstream_kind, host, port, timeout).map_err(|err| err.to_string())?;
    Ok(EndpointTestDto { ok: true, millis: answer.millis, detail: answer.detail })
}

fn elapsed_millis(started: Instant) -> u64 {
    started.elapsed().as_millis().min(u128::from(u64::MAX)) as u64
}

// ---------------------------------------------------------------------------
// agent-compat domain resolution (2.2.8)
// ---------------------------------------------------------------------------

/// Bounded DNS lookup behind the "verify resolution" button: the renderer shows whether the test domain
/// comes back as a fake-ip (198.18.0.0/15) or a real public address.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ResolveDto {
    /// Bare hostname actually looked up (after stripping scheme / wildcard prefix / port).
    pub domain: String,
    /// Resolved IP addresses; empty when the lookup failed.
    pub ips: Vec<String>,
    /// Human-readable reason when the lookup did not answer; empty on success.
    pub error: String,
}

/// How long the system resolver gets before we call it unreachable.
pub const RESOLVE_TIMEOUT: Duration = Duration::from_secs(4);

/// Strip scheme, wildcard prefix (`+.` / `*.`), userinfo and a `:port` suffix from a compat-list entry,
/// leaving a bare hostname. An entry with no usable host resolves to empty.
pub fn normalize_resolve_host(input: &str) -> String {
    let mut host = input.trim().to_string();
    if let Some(idx) = host.find("://") {
        host = host[idx + 3..].to_string();
    }
    host = host.trim_start_matches('/').to_string();
    // mihomo wildcard syntax: `+.claude.ai` / `*.claude.ai` both mean the apex and its subdomains.
    if let Some(rest) = host.strip_prefix("+.").or_else(|| host.strip_prefix("*.")) {
        host = rest.to_string();
    }
    if let Some(at) = host.rfind('@') {
        host = host[at + 1..].to_string();
    }
    // Bare IPv4/hostname: the colon suffix is a port. A bracketed IPv6 literal is left alone.
    if let Some(colon) = host.rfind(':') {
        if !host.starts_with('[') {
            host = host[..colon].to_string();
        }
    }
    host.trim_matches('/').to_ascii_lowercase()
}

/// Resolve the given compat-list entry through the system resolver (which, under the TUN, is mihomo's
/// DNS). The renderer decides fake-ip vs public; this command only reports the raw addresses and an honest
/// error. The lookup is bounded by [`RESOLVE_TIMEOUT`] so a hung resolver cannot stall the UI thread.
pub fn resolve_domain(input: &str) -> ResolveDto {
    let normalized = normalize_resolve_host(input);
    let domain = if normalized.is_empty() { "claude.ai".to_string() } else { normalized };

    let (tx, rx) = std::sync::mpsc::channel();
    let lookup = domain.clone();
    let worker = std::thread::spawn(move || match (lookup.as_str(), 443).to_socket_addrs() {
        Ok(iter) => {
            let ips: Vec<String> = iter.map(|addr| addr.ip().to_string()).collect();
            let _ = tx.send(Ok(ips));
        }
        Err(err) => {
            let _ = tx.send(Err(err.to_string()));
        }
    });

    match rx.recv_timeout(RESOLVE_TIMEOUT) {
        Ok(Ok(ips)) => {
            worker.join().ok();
            ResolveDto { domain, ips, error: String::new() }
        }
        Ok(Err(err)) => {
            worker.join().ok();
            ResolveDto { domain, ips: Vec::new(), error: err }
        }
        Err(_) => ResolveDto {
            domain,
            ips: Vec::new(),
            error: "resolution timed out after 4s".to_string(),
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{BufRead, Read, Write};
    use std::net::TcpListener;
    use std::thread;

    fn row(port: u16, address: &str, process: &str, pid: u32) -> TcpListenerInfo {
        TcpListenerInfo {
            address: address.to_string(),
            port,
            pid,
            process: Some(process.to_string()),
        }
    }

    #[test]
    fn normalizes_compat_hostnames() {
        let cases = [
            ("+.claude.ai", "claude.ai"),
            ("*.anthropic.com", "anthropic.com"),
            ("https://openai.com", "openai.com"),
            ("http://chatgpt.com/", "chatgpt.com"),
            ("localhost:8080", "localhost"),
            ("user@example.com", "example.com"),
        ];
        for (raw, want) in cases {
            assert_eq!(normalize_resolve_host(raw), want, "{raw}");
        }
        // An empty entry falls back to claude.ai at the resolve boundary.
        assert_eq!(resolve_domain("").domain, "claude.ai");
        assert_eq!(resolve_domain("   ").domain, "claude.ai");
    }

    #[test]
    fn a_failed_probe_is_cached_for_thirty_minutes_and_not_retried() {
        let store = ProbeStore::new();
        let calls = std::cell::Cell::new(0);
        let failing = |_key: &str| {
            calls.set(calls.get() + 1);
            Err::<IpProbe, _>(ProbeError::Timeout)
        };

        let first = store.probe_with(false, failing);
        assert_eq!(first.state, "failed");
        assert!(first.detail.contains("probe timed out"), "{}", first.detail);
        assert_eq!(calls.get(), 2, "one attempt per route");

        let second = store.probe_with(false, |_key| {
            calls.set(calls.get() + 1);
            Ok(IpProbe::new("203.0.113.1", "SG"))
        });
        assert_eq!(second.state, "failed", "the negative cache answered");
        assert_eq!(calls.get(), 2, "no new request was made inside the window");

        let forced = store.probe_with(true, |key| {
            if key == KEY_PROXY {
                Ok(IpProbe::new("203.0.113.9", "SG"))
            } else {
                Ok(IpProbe::new("198.51.100.2", ""))
            }
        });
        assert_eq!(forced.state, "ok");
        assert_eq!(forced.proxy_country, "SG");
        // The negative cache is gone: a plain call now reuses the fresh result instead of failing.
        let reused = store.probe_with(false, |_key| {
            calls.set(calls.get() + 1);
            Err::<IpProbe, _>(ProbeError::Timeout)
        });
        assert_eq!(reused.state, "ok");
        assert!(reused.cached, "the positive result answered from cache");
        assert_eq!(calls.get(), 2, "still no extra network call");
    }

    #[test]
    fn one_route_failing_is_partial_not_a_failure() {
        let store = ProbeStore::new();
        let dto = store.probe_with(true, |key| {
            if key == KEY_PROXY {
                Err(ProbeError::Status(503))
            } else {
                Ok(IpProbe::new("198.51.100.2", "CN"))
            }
        });
        assert_eq!(dto.state, "partial");
        assert_eq!(dto.direct_ip, "198.51.100.2");
        assert!(dto.proxy_ip.is_empty());
        assert!(dto.detail.contains("HTTP 503"), "{}", dto.detail);
        // The failing side carries its own reason, so the tile can say why instead of showing an old IP.
        assert!(dto.proxy_error.contains("HTTP 503"), "{}", dto.proxy_error);
        assert!(dto.direct_error.is_empty(), "{}", dto.direct_error);
    }

    /// A forced probe is the one a preset switch makes: it must not be answered by the positive cache, and it
    /// must not be short-circuited by the negative one either.
    #[test]
    fn a_forced_probe_ignores_both_caches() {
        let store = ProbeStore::new();
        let calls = std::cell::Cell::new(0);
        let ok = |_key: &str| {
            calls.set(calls.get() + 1);
            Ok::<IpProbe, ProbeError>(IpProbe::new("203.0.113.9", "SG"))
        };
        assert!(!store.probe_with(true, ok).cached);

        // Inside the positive TTL a plain call is served from the cache…
        let reused = store.probe_with(false, |_key| {
            calls.set(calls.get() + 1);
            Ok(IpProbe::new("203.0.113.9", "SG"))
        });
        assert!(reused.cached);
        assert_eq!(calls.get(), 2, "the cache answered, no network call");

        // …and a forced call goes to the network anyway, twice (one per route).
        let forced = store.probe_with(true, |_key| {
            calls.set(calls.get() + 1);
            Err::<IpProbe, _>(ProbeError::Timeout)
        });
        assert!(!forced.cached);
        assert_eq!(calls.get(), 4, "a forced probe always dials both routes");
        assert_eq!(forced.state, "failed");
        assert!(forced.proxy_error.contains("probe timed out"), "{}", forced.proxy_error);
        assert!(forced.direct_error.contains("probe timed out"), "{}", forced.direct_error);
        assert!(forced.proxy_ip.is_empty() && forced.direct_ip.is_empty());
    }

    #[test]
    fn local_proxy_detection_flags_known_ports_and_images_only() {
        let table = vec![
            row(3389, "0.0.0.0", "svchost.exe", 900),
            row(7890, "127.0.0.1", "clash-verge.exe", 901),
            row(1080, "127.0.0.1", "svchost.exe", 902),
            row(11808, "127.0.0.1", "xray.exe", 903),
            row(5555, "127.0.0.1", "tool.exe", 904),
        ];
        let found = classify_local_proxies(&table);
        assert_eq!(found.len(), 3, "{found:?}");
        assert_eq!(found[0].port, 11808, "a pinned port leads");
        assert_eq!(found[0].kind, "proxy");
        assert_eq!(found[1].port, 1080, "well-known port without a proxy image");
        assert_eq!(found[1].kind, "port");
        assert_eq!(found[2].port, 7890);
        assert_eq!(found[2].process, "clash-verge.exe");
    }

    #[test]
    fn a_detected_row_carries_the_handshake_protocol_and_latency() {
        // A real SOCKS5 greeting: the sweep must report `socks5` and a measured round-trip, not just "open".
        let socks = TcpListener::bind(("127.0.0.1", 0)).expect("bind");
        let socks_port = socks.local_addr().expect("addr").port();
        thread::spawn(move || {
            for incoming in socks.incoming() {
                let Ok(mut stream) = incoming else { return };
                let mut greeting = [0u8; 3];
                let _ = stream.read_exact(&mut greeting);
                let _ = stream.write_all(&[0x05, 0x00]);
                let mut head = [0u8; 5];
                let _ = stream.read_exact(&mut head);
                let _ = stream.write_all(&[0x05, 0x04, 0x00, 0x01, 0, 0, 0, 0, 0, 0]);
            }
        });

        // A port that is closed by the time the sweep dials it: classified (a well-known proxy port) but no
        // handshake, so the row must stay honest about that.
        let closed_port = {
            let listener = TcpListener::bind(("127.0.0.1", 0)).expect("bind");
            let port = listener.local_addr().expect("addr").port();
            drop(listener);
            port
        };

        let rows = probe_local_proxies(&[
            row(socks_port, "127.0.0.1", "xray.exe", 910),
            row(closed_port, "127.0.0.1", "xray.exe", 911),
        ]);
        assert_eq!(rows.len(), 2, "both candidates are kept: the sweep reports, it does not filter");
        let live = rows.iter().find(|item| item.port == socks_port).expect("socks row");
        assert!(live.ok, "{live:?}");
        assert_eq!(live.proto, "socks5");
        let dead = rows.iter().find(|item| item.port == closed_port).expect("closed row");
        assert!(!dead.ok, "an open-then-closed port proves nothing");
        assert!(dead.proto.is_empty());
        assert_eq!(dead.latency_ms, 0);
    }

    #[test]
    fn endpoint_test_proves_a_socks5_and_an_http_proxy() {
        // SOCKS5: greeting answered with "no auth", then the CONNECT is refused — still proof of life.
        let socks = TcpListener::bind(("127.0.0.1", 0)).expect("bind");
        let socks_port = socks.local_addr().expect("addr").port();
        thread::spawn(move || {
            if let Ok((mut stream, _)) = socks.accept() {
                let mut greeting = [0u8; 3];
                let _ = stream.read_exact(&mut greeting);
                let _ = stream.write_all(&[0x05, 0x00]);
                let mut head = [0u8; 5];
                let _ = stream.read_exact(&mut head);
                let _ = stream.write_all(&[0x05, 0x04, 0x00, 0x01, 0, 0, 0, 0, 0, 0]);
            }
        });
        let report = test_endpoint("socks5", "127.0.0.1", socks_port).expect("socks5");
        assert!(report.ok);
        assert!(report.detail.contains("SOCKS5"), "{}", report.detail);

        let http = TcpListener::bind(("127.0.0.1", 0)).expect("bind");
        let http_port = http.local_addr().expect("addr").port();
        thread::spawn(move || {
            if let Ok((mut stream, _)) = http.accept() {
                let mut reader = std::io::BufReader::new(stream.try_clone().expect("clone"));
                let mut line = String::new();
                while let Ok(read) = reader.read_line(&mut line) {
                    if read == 0 || line == "\r\n" {
                        break;
                    }
                    line.clear();
                }
                let _ = stream.write_all(b"HTTP/1.1 200 Connection established\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
            }
        });
        let report = test_endpoint("http", "127.0.0.1", http_port).expect("http");
        assert!(report.ok);
        assert_eq!(report.detail, "HTTP 200 Connection established");
    }

    #[test]
    fn endpoint_test_rejects_bad_input_and_a_closed_port() {
        assert!(test_endpoint("ftp", "127.0.0.1", 1).is_err());
        assert!(test_endpoint("socks5", "", 1).is_err());
        assert!(test_endpoint("socks5", "127.0.0.1", 0).is_err());

        let port = {
            let listener = TcpListener::bind(("127.0.0.1", 0)).expect("bind");
            listener.local_addr().expect("addr").port()
        };
        let error = test_endpoint("socks5", "127.0.0.1", port).expect_err("nothing listening");
        assert!(!error.is_empty());
    }
}
