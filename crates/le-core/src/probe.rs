//! What the world sees: the exit address through the local upstream, and the address a direct
//! connection leaves from.
//!
//! Two rules shape this module:
//!
//! 1. **No proxy library on the plain-HTTP path, and one bounded TLS path (2.3.1).** The upstream is a SOCKS5
//!    port on loopback, so a hand-written SOCKS5 greeting is smaller and easier to audit than a proxy crate.
//!    2.3.0 was built without TLS, which made every IPv6 echo service answer `301` to `https://…` over plain
//!    HTTP; P2 then read the redirect page as "could not be parsed" (`response-html`). [`fetch_https_via_proxy`]
//!    is the one TLS consumer: `ureq`'s rustls client, pointed at the same loopback upstream, used only by the
//!    probes whose services no longer speak plain HTTP (P2's IPv6 echoes, P4's region echo).
//! 2. **A failure is remembered, not retried.** "Refresh IP" is a user action; a broken upstream must not turn
//!    the overview into a request loop against a third-party service, so a failed probe is cached for
//!    [`NEGATIVE_TTL`] (contract-adjacent: 30 minutes) and reported as a stale error instead.
//!
//! Nothing here logs. Every string that leaves this module is the address, a country code, or a short
//! reason without the payload body.

use std::collections::HashMap;
use std::fmt;
use std::io::{Read, Write};
use std::net::{SocketAddr, TcpStream, ToSocketAddrs};
use std::time::{Duration, Instant};

use crate::config::UpstreamKind;

/// Default loopback SOCKS5 port of the bundled upstream.
pub const DEFAULT_PROXY_PORT: u16 = 11808;
/// Every probe is bounded by this, end to end (the command layer promises ≤ 3 s).
pub const DEFAULT_TIMEOUT: Duration = Duration::from_secs(3);
/// A failed probe is not retried for half an hour.
pub const NEGATIVE_TTL: Duration = Duration::from_secs(30 * 60);
/// Response bodies are tiny JSON; anything larger is not an address service.
const MAX_BODY: usize = 8 * 1024;

/// `1.2.3.4` plus the country the address service reported (empty when the service does not say).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct IpProbe {
    pub ip: String,
    pub country: String,
}

impl IpProbe {
    pub fn new(ip: impl Into<String>, country: impl Into<String>) -> Self {
        Self { ip: ip.into(), country: country.into() }
    }

    pub fn is_empty(&self) -> bool {
        self.ip.is_empty()
    }
}

/// Where to ask. Split out from the URL so a test can point both probes at a loopback listener.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Endpoint {
    pub host: String,
    pub port: u16,
    pub path: String,
}

impl Default for Endpoint {
    fn default() -> Self {
        Self {
            host: "ip-api.com".to_string(),
            port: 80,
            // `countryCode` is the only extra field; `query` is the address itself.
            path: "/json/?fields=status,countryCode,query".to_string(),
        }
    }
}

impl Endpoint {
    pub fn new(host: impl Into<String>, port: u16, path: impl Into<String>) -> Self {
        Self { host: host.into(), port, path: path.into() }
    }

    /// `host:port`, as SOCKS5 and the `Host:` header both want it.
    pub fn authority(&self) -> String {
        format!("{}:{}", self.host, self.port)
    }
}

/// The direct-lookup services used forthe direct IP (local) tile, in the order they are tried.
///
/// Why domestic: with `cn-direct` loaded, `GEOSITE,cn` / `GEOIP,CN` send these names out of the physical
/// NIC, so the answer is the address the machine is seen as **directly**. `ip-api.com` is on the other side
/// of `MATCH,PROXY`: asking it under `cn-direct` measured the proxy's exit and printed it as "direct"
/// (a real 2.0.0 defect: the proxy's own exit address appeared in the direct tile).
///
/// `ip.3322.net` answers with a bare address; `myip.ipip.net` answers in prose (prose such as `current IP: ... from: ...`), so
/// [`parse_payload`] has to pull the address out of running text.
pub fn domestic_endpoints() -> Vec<Endpoint> {
    vec![
        Endpoint::new("ip.3322.net", 80, "/"),
        Endpoint::new("myip.ipip.net", 80, "/"),
    ]
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ProbeError {
    /// The address service did not answer inside the budget.
    Timeout,
    /// Connect/read failed; the detail is a socket message, never a payload.
    Transport(String),
    /// A reply arrived but was not HTTP 200.
    Status(u16),
    /// The body parsed as neither JSON nor a bare address.
    Payload(String),
    /// The SOCKS5 conversation was refused or malformed.
    Socks(String),
}

impl fmt::Display for ProbeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ProbeError::Timeout => write!(f, "probe timed out"),
            ProbeError::Transport(detail) => write!(f, "connect failed: {detail}"),
            ProbeError::Status(code) => write!(f, "service returned HTTP {code}"),
            ProbeError::Payload(detail) => write!(f, "response could not be parsed: {detail}"),
            ProbeError::Socks(detail) => write!(f, "SOCKS5 handshake failed: {detail}"),
        }
    }
}

impl std::error::Error for ProbeError {}

// ---------------------------------------------------------------------------
// payload parsing
// ---------------------------------------------------------------------------

/// `{"status":"success","countryCode":"SG","query":"1.2.3.4"}` → `IpProbe`, and a bare address
/// (what `ifconfig.me` style services return, IPv4 **or** IPv6) as well. Anything else is `None`.
///
/// 2.3.1 (T1.1): this used to accept IPv4 only, so an IPv6 echo service that answered correctly was reported
/// as "could not be parsed". Every IPv6-only host therefore was permanently `untested` even though the
/// answer was sitting in the body.
pub fn parse_payload(text: &str) -> Option<IpProbe> {
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return None;
    }
    if trimmed.starts_with('{') {
        let value: serde_json::Value = serde_json::from_str(trimmed).ok()?;
        if value.get("status").and_then(|v| v.as_str()) == Some("fail") {
            return None;
        }
        let ip = ["query", "ip", "origin"]
            .iter()
            .find_map(|key| value.get(*key).and_then(|v| v.as_str()))
            .map(str::trim)?;
        if !is_ip_literal(ip) {
            return None;
        }
        let country = ["countryCode", "country_code", "country"]
            .iter()
            .find_map(|key| value.get(*key).and_then(|v| v.as_str()))
            .map(|code| code.trim().to_ascii_uppercase())
            .filter(|code| (2..=3).contains(&code.len()) && code.chars().all(|c| c.is_ascii_alphabetic()))
            .unwrap_or_default();
        return Some(IpProbe::new(ip, country));
    }
    let first = trimmed.lines().next()?.trim();
    if is_ip_literal(first) {
        return Some(IpProbe::new(unbracket(first), ""));
    }
    // Prose: `current IP: 1.2.3.4  from: China Hunan Changsha  Telecom`. The address is the first dotted quad
    // (or, for an IPv6 echo that answers in prose, the first colon-grouped literal) anywhere in the first
    // line; everything after it is a region string we do not try to interpret.
    if let Some(ip) = first_ipv4(first) {
        return Some(IpProbe::new(ip, ""));
    }
    if let Some(ip) = first_ipv6(first) {
        return Some(IpProbe::new(ip, ""));
    }
    None
}

/// A stable, body-free tag for an unparseable reply, so evidence lines carry a whole word instead of the
/// head of an HTML page (`response_could_not_be_parsed:_response_h` was the 2.3.0 field defect).
pub fn payload_tag(body: &str) -> &'static str {
    let trimmed = body.trim_start();
    if trimmed.is_empty() {
        return "empty";
    }
    let lower: String = trimmed.chars().take(16).collect::<String>().to_ascii_lowercase();
    if lower.starts_with('<') || lower.starts_with("<!doctype") {
        // A redirect page or a challenge page: recognised, never mined for an address. Extracting a literal
        // out of arbitrary markup has no reliable rule (the page may quote its own IPv6 address), so the
        // honest answer is the tag itself and `untested` stays visible.
        return "html";
    }
    "unparsed"
}

fn payload_error(body: &str) -> ProbeError {
    ProbeError::Payload(payload_tag(body).to_string())
}

/// The first `a.b.c.d` token in `text`, punctuation-stripped on both sides.
fn first_ipv4(text: &str) -> Option<&str> {
    let bytes = text.as_bytes();
    let mut start = 0;
    while start < bytes.len() {
        if !bytes[start].is_ascii_digit() {
            start += 1;
            continue;
        }
        let mut end = start;
        while end < bytes.len()
            && (bytes[end].is_ascii_digit() || bytes[end] == b'.')
        {
            end += 1;
        }
        let candidate = text[start..end].trim_end_matches('.');
        if is_ipv4(candidate) {
            return Some(candidate);
        }
        start = end.max(start + 1);
    }
    None
}

fn is_ipv4(text: &str) -> bool {
    text.parse::<std::net::Ipv4Addr>().is_ok()
}

fn is_ipv6(text: &str) -> bool {
    unbracket(text).parse::<std::net::Ipv6Addr>().is_ok()
}

fn is_ip_literal(text: &str) -> bool {
    is_ipv4(text) || is_ipv6(text)
}

/// `[2001:db8::1]` → `2001:db8::1`; an address is never shown with URL brackets.
fn unbracket(text: &str) -> &str {
    let trimmed = text.trim();
    let stripped = trimmed.strip_prefix('[').and_then(|rest| rest.strip_suffix(']')).unwrap_or(trimmed);
    stripped
}

/// The first colon-grouped IPv6 literal in `text`, punctuation-stripped.
///
/// A token scan, not a regex: candidate runs of `0-9a-fA-F:.` are tried as an address. A time stamp
/// (`12:30:45`) and a CSS colour (`#fff`) never parse as IPv6, so they fall through.
fn first_ipv6(text: &str) -> Option<&str> {
    let bytes = text.as_bytes();
    let mut start = 0;
    while start < bytes.len() {
        if !(bytes[start].is_ascii_hexdigit() || bytes[start] == b':') {
            start += 1;
            continue;
        }
        let mut end = start;
        while end < bytes.len()
            && (bytes[end].is_ascii_hexdigit() || bytes[end] == b':' || bytes[end] == b'.')
        {
            end += 1;
        }
        let candidate = text[start..end].trim_matches(':');
        if candidate.contains(':') && is_ipv6(candidate) {
            return Some(candidate);
        }
        start = end.max(start + 1);
    }
    None
}

/// A short, body-free failure word for an evidence line: `timeout`, `http-301`, `payload:html`,
/// `transport:connect-refused`. Never a payload, never truncated mid-word.
pub fn failure_code(err: &ProbeError) -> String {
    match err {
        ProbeError::Timeout => "timeout".to_string(),
        ProbeError::Transport(detail) => format!("transport:{}", token(detail)),
        ProbeError::Status(code) => format!("http-{code}"),
        ProbeError::Payload(tag) => format!("payload:{tag}"),
        ProbeError::Socks(detail) => format!("socks:{}", token(detail)),
    }
}

/// The first few words of a socket/error message, hyphenated: enough to tell a refusal from a timeout.
fn token(text: &str) -> String {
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

// ---------------------------------------------------------------------------
// direct probe (no proxy of any kind)
// ---------------------------------------------------------------------------

/// Ask the address service directly. `proxy(None)` is the whole point: neither WinINET nor
/// `HTTP_PROXY`/`HTTPS_PROXY` may be consulted, so this measures the machine's own path.
pub fn fetch_direct(endpoint: &Endpoint, timeout: Duration) -> Result<IpProbe, ProbeError> {
    if timeout.is_zero() {
        return Err(ProbeError::Timeout);
    }
    let agent = ureq::Agent::new_with_config(
        ureq::Agent::config_builder()
            .proxy(None)
            .timeout_global(Some(timeout))
            .http_status_as_error(false)
            .max_redirects(0)
            // No keep-alive, no pool: a probe has to measure *this* moment. A socket kept from before a
            // preset switch would still be dialling the old path, which is precisely the stale answer this
            // probe exists to rule out.
            .max_idle_connections(0)
            .max_idle_connections_per_host(0)
            .build(),
    );
    let url = format!("http://{}{}", endpoint.authority(), endpoint.path);
    let mut response = agent
        .get(&url)
        .header("Connection", "close")
        .header("Accept", "application/json")
        .call()
        .map_err(|err| map_ureq_error(&err))?;
    let status = response.status().as_u16();
    let text = response
        .body_mut()
        .with_config()
        .limit(MAX_BODY as u64)
        .read_to_string()
        .map_err(|err| ProbeError::Transport(err.to_string()))?;
    if status != 200 {
        return Err(ProbeError::Status(status));
    }
    parse_payload(&text).ok_or_else(|| payload_error(&text))
}

/// Try each endpoint in order; the first usable answer wins. The last error is returned only if every
/// service failed, so the caller can name the reason instead of reporting one anonymous failure.
pub fn fetch_direct_any(endpoints: &[Endpoint], timeout: Duration) -> Result<IpProbe, ProbeError> {
    let mut last = ProbeError::Timeout;
    for endpoint in endpoints {
        match fetch_direct(endpoint, timeout) {
            Ok(probe) if !probe.is_empty() => return Ok(probe),
            Ok(_) => last = ProbeError::Payload("empty address".to_string()),
            Err(err) => last = err,
        }
    }
    Err(last)
}

fn map_ureq_error(err: &ureq::Error) -> ProbeError {
    let text = err.to_string();
    if text.to_ascii_lowercase().contains("timed out") || text.to_ascii_lowercase().contains("timeout") {
        ProbeError::Timeout
    } else {
        ProbeError::Transport(text)
    }
}

// ---------------------------------------------------------------------------
// SOCKS5 probe
// ---------------------------------------------------------------------------

/// Ask the address service **through** the loopback SOCKS5 upstream: the answer is the exit address the
/// proxy actually uses.
pub fn fetch_via_socks5(
    proxy: SocketAddr,
    endpoint: &Endpoint,
    timeout: Duration,
) -> Result<IpProbe, ProbeError> {
    if timeout.is_zero() {
        return Err(ProbeError::Timeout);
    }
    let deadline = Instant::now() + timeout;
    let stream = socks5_connect(proxy, &endpoint.host, endpoint.port, deadline)?;
    let body = http_get_over(stream, endpoint, deadline)?;
    parse_payload(&body).ok_or_else(|| payload_error(&body))
}

/// Ask the address service through an **HTTP** upstream: open a `CONNECT` tunnel, then send the plain GET
/// over it. Same measurement as [`fetch_via_socks5`], for the installs whose upstream speaks HTTP.
pub fn fetch_via_http_proxy(
    proxy: SocketAddr,
    endpoint: &Endpoint,
    timeout: Duration,
) -> Result<IpProbe, ProbeError> {
    if timeout.is_zero() {
        return Err(ProbeError::Timeout);
    }
    let deadline = Instant::now() + timeout;
    let stream = http_connect(proxy, endpoint, deadline)?;
    let body = http_get_over(stream, endpoint, deadline)?;
    parse_payload(&body).ok_or_else(|| payload_error(&body))
}

/// Ask an **HTTPS** service through the same upstream. 2.3.1 (T1.1): the IPv6 echo services answer `301` to
/// `https://…` over plain HTTP, and reading that redirect page was the whole of P2's field failure. Only the
/// probes whose service no longer speaks plain HTTP use this path; every other probe keeps its hand-written
/// plain-HTTP socket.
///
/// SOCKS5 uses the `socks5h` dialect so the **exit** resolves the name: asking the local stub to resolve would
/// measure the Chinese resolver instead of the tunnel.
pub fn fetch_https_via_proxy(
    kind: UpstreamKind,
    proxy: SocketAddr,
    endpoint: &Endpoint,
    timeout: Duration,
) -> Result<IpProbe, ProbeError> {
    let text = fetch_https_text_via_proxy(kind, proxy, endpoint, timeout)?;
    parse_payload(&text).ok_or_else(|| payload_error(&text))
}

/// The raw body of one HTTPS reading **directly**, with no upstream: what a site sees from this machine.
pub fn fetch_https_text_direct(endpoint: &Endpoint, timeout: Duration) -> Result<String, ProbeError> {
    if timeout.is_zero() {
        return Err(ProbeError::Timeout);
    }
    let agent = ureq::Agent::new_with_config(
        ureq::Agent::config_builder()
            .timeout_global(Some(timeout))
            .http_status_as_error(false)
            .max_redirects(0)
            .max_idle_connections(0)
            .max_idle_connections_per_host(0)
            .build(),
    );
    let url = format!("https://{}{}", endpoint.authority(), endpoint.path);
    let mut response = agent
        .get(&url)
        .header("Connection", "close")
        .call()
        .map_err(|err| map_ureq_error(&err))?;
    let status = response.status().as_u16();
    let text = response
        .body_mut()
        .with_config()
        .limit(MAX_BODY as u64)
        .read_to_string()
        .map_err(|err| ProbeError::Transport(err.to_string()))?;
    if status != 200 {
        return Err(ProbeError::Status(status));
    }
    Ok(text)
}

/// One address read through an HTTPS echo, directly.
pub fn fetch_https_direct(endpoint: &Endpoint, timeout: Duration) -> Result<IpProbe, ProbeError> {
    let text = fetch_https_text_direct(endpoint, timeout)?;
    parse_payload(&text).ok_or_else(|| payload_error(&text))
}

/// One HTTPS reading **directly to a pinned address**: the name stays in SNI and `Host:`, the connection goes
/// to `address`. 2.3.1 (T1.1): this machine's resolver answers these names with `198.18.0.0/15` stubs, so a
/// by-name direct connect can never reach an IPv6 echo. Pinning the address keeps the certificate check honest
/// (the name is still the one in the URL) while making the reading possible at all.
pub fn fetch_https_pinned(
    endpoint: &Endpoint,
    address: std::net::IpAddr,
    timeout: Duration,
) -> Result<IpProbe, ProbeError> {
    if timeout.is_zero() {
        return Err(ProbeError::Timeout);
    }
    let agent = ureq::Agent::with_parts(
        ureq::Agent::config_builder()
            .timeout_global(Some(timeout))
            .http_status_as_error(false)
            .max_redirects(0)
            .max_idle_connections(0)
            .max_idle_connections_per_host(0)
            .build(),
        ureq::unversioned::transport::DefaultConnector::default(),
        PinnedResolver { host: endpoint.host.clone(), address },
    );
    let url = format!("https://{}{}", endpoint.authority(), endpoint.path);
    let mut response = agent
        .get(&url)
        .header("Connection", "close")
        .call()
        .map_err(|err| map_ureq_error(&err))?;
    let status = response.status().as_u16();
    let text = response
        .body_mut()
        .with_config()
        .limit(MAX_BODY as u64)
        .read_to_string()
        .map_err(|err| ProbeError::Transport(err.to_string()))?;
    if status != 200 {
        return Err(ProbeError::Status(status));
    }
    parse_payload(&text).ok_or_else(|| payload_error(&text))
}

/// Answers one name with one fixed address. Anything else falls back to the system lookup, so an unexpected
/// redirect cannot silently reuse the pin.
#[derive(Debug)]
struct PinnedResolver {
    host: String,
    address: std::net::IpAddr,
}

impl ureq::unversioned::resolver::Resolver for PinnedResolver {
    fn resolve(
        &self,
        uri: &ureq::http::Uri,
        config: &ureq::config::Config,
        timeout: ureq::unversioned::transport::NextTimeout,
    ) -> Result<ureq::unversioned::resolver::ResolvedSocketAddrs, ureq::Error> {
        if !uri.host().is_some_and(|host| host.eq_ignore_ascii_case(&self.host)) {
            return ureq::unversioned::resolver::DefaultResolver::default().resolve(uri, config, timeout);
        }
        let port = uri.port_u16().unwrap_or(443);
        let mut addrs = ureq::unversioned::resolver::Resolver::empty(self);
        addrs.push(std::net::SocketAddr::new(self.address, port));
        Ok(addrs)
    }
}

/// The AAAA records for `host`, answered by **DoH through the upstream**: the local resolver is exactly what P2
/// cannot trust (it stubs these names). `dns.google` is used because it answers the same JSON to a plain GET
/// with no `Accept` negotiation.
pub fn resolve_aaaa_via_doh(
    kind: UpstreamKind,
    proxy: SocketAddr,
    host: &str,
    timeout: Duration,
) -> Result<Vec<std::net::IpAddr>, ProbeError> {
    let path = format!("/resolve?name={host}&type=AAAA");
    let endpoint = Endpoint::new("dns.google", 443, &path);
    let text = fetch_https_text_via_proxy(kind, proxy, &endpoint, timeout)?;
    aaaa_from_doh_json(&text)
}

/// The AAAA answers in one `dns.google/resolve` body. Split out so the sample test can read a real body
/// without a network.
pub fn aaaa_from_doh_json(text: &str) -> Result<Vec<std::net::IpAddr>, ProbeError> {
    let json: serde_json::Value =
        serde_json::from_str(text).map_err(|err| ProbeError::Payload(err.to_string()))?;
    let status = json.get("Status").and_then(|value| value.as_u64()).unwrap_or(0);
    if status != 0 {
        return Err(ProbeError::Payload(format!("doh-status:{status}")));
    }
    let mut out: Vec<std::net::IpAddr> = Vec::new();
    for answer in json.get("Answer").and_then(|value| value.as_array()).into_iter().flatten() {
        if answer.get("type").and_then(|value| value.as_u64()) != Some(28) {
            continue;
        }
        if let Some(data) = answer.get("data").and_then(|value| value.as_str()) {
            if let Ok(address) = data.trim().parse::<std::net::IpAddr>() {
                if address.is_ipv6() && !out.contains(&address) {
                    out.push(address);
                }
            }
        }
    }
    if out.is_empty() {
        return Err(ProbeError::Payload("doh-no-aaaa".to_string()));
    }
    Ok(out)
}

/// The raw body of one HTTPS reading through the upstream. P4's region echoes answer `loc=SG` or `SG`, not an
/// address, so they need the text rather than a parsed address.
pub fn fetch_https_text_via_proxy(
    kind: UpstreamKind,
    proxy: SocketAddr,
    endpoint: &Endpoint,
    timeout: Duration,
) -> Result<String, ProbeError> {
    if timeout.is_zero() {
        return Err(ProbeError::Timeout);
    }
    let scheme = match kind {
        UpstreamKind::Socks5 => "socks5h",
        UpstreamKind::Http => "http",
    };
    let configured = ureq::Proxy::new(&format!("{scheme}://{proxy}"))
        .map_err(|err| ProbeError::Transport(err.to_string()))?;
    let agent = ureq::Agent::new_with_config(
        ureq::Agent::config_builder()
            .proxy(Some(configured))
            .timeout_global(Some(timeout))
            .http_status_as_error(false)
            .max_redirects(0)
            .max_idle_connections(0)
            .max_idle_connections_per_host(0)
            .build(),
    );
    let url = format!("https://{}{}", endpoint.authority(), endpoint.path);
    let mut response = agent
        .get(&url)
        .header("Connection", "close")
        .call()
        .map_err(|err| map_ureq_error(&err))?;
    let status = response.status().as_u16();
    let text = response
        .body_mut()
        .with_config()
        .limit(MAX_BODY as u64)
        .read_to_string()
        .map_err(|err| ProbeError::Transport(err.to_string()))?;
    if status != 200 {
        return Err(ProbeError::Status(status));
    }
    Ok(text)
}

/// Open an HTTP `CONNECT` tunnel and leave the stream positioned for one request.
fn http_connect(proxy: SocketAddr, endpoint: &Endpoint, deadline: Instant) -> Result<TcpStream, ProbeError> {
    let mut stream = TcpStream::connect_timeout(&proxy, remaining(deadline)?)
        .map_err(|err| ProbeError::Transport(err.to_string()))?;
    arm(&stream, deadline)?;
    let request = format!(
        "CONNECT {} HTTP/1.1\r\nHost: {}\r\nUser-Agent: LocalEgress/2.3\r\n\r\n",
        endpoint.authority(),
        endpoint.authority()
    );
    stream
        .write_all(request.as_bytes())
        .map_err(|err| ProbeError::Transport(err.to_string()))?;
    let head = read_head(&mut stream, deadline)?;
    let status_line = head.lines().next().unwrap_or_default();
    let code: u16 = status_line
        .split_whitespace()
        .nth(1)
        .and_then(|code| code.parse().ok())
        .ok_or_else(|| ProbeError::Payload(format!("CONNECT reply unparsed: {status_line}")))?;
    if code != 200 {
        return Err(ProbeError::Status(code));
    }
    Ok(stream)
}

/// One response head, and only the head: the key sites P4 asks redirect in it, and a body would just cost
/// time. `status` is the HTTP code, `location` the `Location:` value verbatim.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct HeadAnswer {
    pub status: u16,
    pub location: String,
}

/// Send a `GET` through the configured upstream and read the status line plus the redirect target.
pub fn head_via_proxy(
    kind: UpstreamKind,
    proxy: SocketAddr,
    endpoint: &Endpoint,
    timeout: Duration,
) -> Result<HeadAnswer, ProbeError> {
    if timeout.is_zero() {
        return Err(ProbeError::Timeout);
    }
    let deadline = Instant::now() + timeout;
    let mut stream = match kind {
        UpstreamKind::Socks5 => socks5_connect(proxy, &endpoint.host, endpoint.port, deadline)?,
        UpstreamKind::Http => http_connect(proxy, endpoint, deadline)?,
    };
    arm(&stream, deadline)?;
    let request = format!(
        "GET {} HTTP/1.1\r\nHost: {}\r\nUser-Agent: LocalEgress/2.3\r\nAccept: */*\r\nConnection: close\r\n\r\n",
        endpoint.path,
        endpoint.authority()
    );
    stream
        .write_all(request.as_bytes())
        .map_err(|err| ProbeError::Transport(err.to_string()))?;
    let head = read_head(&mut stream, deadline)?;
    Ok(parse_head(&head))
}

/// `HTTP/1.1 302 Found` + `Location: …` → [`HeadAnswer`]. Missing pieces are empty, never guesses.
pub fn parse_head(head: &str) -> HeadAnswer {
    let mut lines = head.lines();
    let status = lines
        .next()
        .and_then(|line| line.split_whitespace().nth(1))
        .and_then(|code| code.parse().ok())
        .unwrap_or(0);
    let mut location = String::new();
    for line in lines {
        if let Some((name, value)) = line.split_once(':') {
            if name.trim().eq_ignore_ascii_case("location") {
                location = value.trim().to_string();
                break;
            }
        }
    }
    HeadAnswer { status, location }
}

/// Read an HTTP head (through the blank line) from a stream, bounded by the deadline.
fn read_head(stream: &mut TcpStream, deadline: Instant) -> Result<String, ProbeError> {
    let mut raw = Vec::new();
    let mut chunk = [0u8; 512];
    loop {
        arm(stream, deadline)?;
        let read = stream.read(&mut chunk).map_err(|err| match err.kind() {
            std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut => ProbeError::Timeout,
            other => ProbeError::Transport(other.to_string()),
        })?;
        if read == 0 {
            return Err(ProbeError::Payload("proxy closed the CONNECT before answering".to_string()));
        }
        raw.extend_from_slice(&chunk[..read]);
        if raw.windows(4).any(|window| window == b"\r\n\r\n") {
            return Ok(String::from_utf8_lossy(&raw).into_owned());
        }
        if raw.len() > MAX_BODY {
            return Err(ProbeError::Payload("CONNECT reply head too long".to_string()));
        }
    }
}

/// Route one measurement through whatever the config's upstream speaks.
pub fn fetch_via_proxy(
    kind: UpstreamKind,
    proxy: SocketAddr,
    endpoint: &Endpoint,
    timeout: Duration,
) -> Result<IpProbe, ProbeError> {
    match kind {
        UpstreamKind::Socks5 => fetch_via_socks5(proxy, endpoint, timeout),
        UpstreamKind::Http => fetch_via_http_proxy(proxy, endpoint, timeout),
    }
}

/// The SOCKS5 greeting only: proves a SOCKS5 server is listening and accepts "no authentication".
///
/// Used by the endpoint test, where a refused `CONNECT` is still a live proxy — the refusal *is* the
/// proof that the protocol answered.
pub fn socks5_greeting(proxy: SocketAddr, deadline: Instant) -> Result<(), ProbeError> {
    let mut stream = TcpStream::connect_timeout(&proxy, remaining(deadline)?)
        .map_err(|err| ProbeError::Transport(err.to_string()))?;
    arm(&stream, deadline)?;
    stream
        .write_all(&[0x05, 0x01, 0x00])
        .map_err(|err| ProbeError::Transport(err.to_string()))?;
    let mut choice = [0u8; 2];
    stream
        .read_exact(&mut choice)
        .map_err(|err| ProbeError::Transport(err.to_string()))?;
    if choice[0] != 0x05 || choice[1] != 0x00 {
        return Err(ProbeError::Socks(format!(
            "reply {:#04x}/{:#04x} is not SOCKS5 no-auth",
            choice[0], choice[1]
        )));
    }
    Ok(())
}

/// A proved handshake against one local proxy: the protocol that answered, its round-trip, and a short
/// detail string (never a payload body).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HandshakeAnswer {
    pub kind: UpstreamKind,
    pub millis: u64,
    pub detail: String,
}

/// The HTTP `CONNECT` greeting: proves a real HTTP proxy accepted the CONNECT tunnel.
///
/// A plain web server (an HTTP.sys endpoint under PID 4, an app's local REST API) does not understand
/// CONNECT and answers `400` / `404` / `405` / `501` — or a `200` HTML page. Those are not proxies and
/// must not be accepted. Only a `200` "Connection established" (the RFC 9110 CONNECT success status)
/// counts; any other 4xx/5xx code is rejected, and a `200` whose body looks like an HTML page is rejected
/// too, because a real tunnel never serves a web page.
pub fn http_connect_greeting(address: SocketAddr, deadline: Instant) -> Result<String, ProbeError> {
    let left = deadline.saturating_duration_since(Instant::now());
    if left.is_zero() {
        return Err(ProbeError::Timeout);
    }
    let mut stream = TcpStream::connect_timeout(&address, left)
        .map_err(|err| ProbeError::Transport(err.to_string()))?;
    arm(&stream, deadline)?;
    let request = "CONNECT 127.0.0.1:443 HTTP/1.1\r\nHost: 127.0.0.1:443\r\nUser-Agent: LocalEgress/2.2\r\nConnection: close\r\n\r\n";
    stream
        .write_all(request.as_bytes())
        .map_err(|err| ProbeError::Transport(err.to_string()))?;
    let mut buffer = [0u8; 256];
    let read = stream.read(&mut buffer).map_err(|err| match err.kind() {
        std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut => ProbeError::Timeout,
        other => ProbeError::Transport(other.to_string()),
    })?;
    let head = String::from_utf8_lossy(&buffer[..read]).to_string();
    let status_line = head.lines().next().unwrap_or("");
    let mut parts = status_line.split_whitespace();
    let version = parts.next().unwrap_or("");
    if !version.starts_with("HTTP/") {
        return Err(ProbeError::Payload("reply is not HTTP".to_string()));
    }
    let code: u16 = parts
        .next()
        .and_then(|code| code.parse().ok())
        .ok_or_else(|| ProbeError::Payload(format!("status line unparsed: {status_line}")))?;
    if code != 200 {
        return Err(ProbeError::Status(code));
    }
    // A real CONNECT tunnel stays open; it never returns an HTML page. A 200 carrying markup is a plain
    // web endpoint answering an unknown method, not a proxy.
    let body = head.split("\r\n\r\n").nth(1).unwrap_or_default().to_ascii_lowercase();
    if body.starts_with("<html") || body.starts_with("<!doctype") {
        return Err(ProbeError::Payload("200 body looks like a web page, not a proxy tunnel".to_string()));
    }
    Ok("HTTP 200 Connection established".to_string())
}

/// Prove one named protocol answers on `host:port`. The handshake is the measurement; no outbound
/// address service is contacted, so this stays a local-only check.
pub fn handshake_kind(
    kind: UpstreamKind,
    host: &str,
    port: u16,
    timeout: Duration,
) -> Result<HandshakeAnswer, ProbeError> {
    let started = Instant::now();
    let address = resolve(host, port)?;
    let detail = match kind {
        UpstreamKind::Socks5 => {
            socks5_greeting(address, started + timeout)?;
            "SOCKS5 reply (no auth)".to_string()
        }
        UpstreamKind::Http => http_connect_greeting(address, started + timeout)?,
    };
    Ok(HandshakeAnswer {
        kind,
        millis: started.elapsed().as_millis().min(u128::from(u64::MAX)) as u64,
        detail,
    })
}

/// Try SOCKS5 first (the usual local proxy), then HTTP. Returns the first protocol that answered, or
/// `None` when neither spoke. Used by the local-proxy sweep: an open port alone is not a proxy.
pub fn probe_kind(host: &str, port: u16, timeout: Duration) -> Option<HandshakeAnswer> {
    for kind in [UpstreamKind::Socks5, UpstreamKind::Http] {
        if let Ok(answer) = handshake_kind(kind, host, port, timeout) {
            return Some(answer);
        }
    }
    None
}

/// Minimal SOCKS5: no auth, CONNECT, domain address type. Returns the tunnelled stream.
pub fn socks5_connect(
    proxy: SocketAddr,
    host: &str,
    port: u16,
    deadline: Instant,
) -> Result<TcpStream, ProbeError> {
    let mut stream = TcpStream::connect_timeout(&proxy, remaining(deadline)?)
        .map_err(|err| ProbeError::Transport(err.to_string()))?;
    arm(&stream, deadline)?;

    // greeting: version 5, one method, "no authentication"
    stream
        .write_all(&[0x05, 0x01, 0x00])
        .map_err(|err| ProbeError::Transport(err.to_string()))?;
    let mut choice = [0u8; 2];
    stream
        .read_exact(&mut choice)
        .map_err(|err| ProbeError::Transport(err.to_string()))?;
    if choice[0] != 0x05 {
        return Err(ProbeError::Socks(format!("version byte was {}", choice[0])));
    }
    if choice[1] != 0x00 {
        return Err(ProbeError::Socks(format!("proxy requires auth method {}", choice[1])));
    }

    // request: CONNECT, domain name, the target port
    let host_bytes = host.as_bytes();
    if host_bytes.is_empty() || host_bytes.len() > 255 {
        return Err(ProbeError::Socks("illegal target host name length".to_string()));
    }
    let mut request = Vec::with_capacity(7 + host_bytes.len());
    request.extend_from_slice(&[0x05, 0x01, 0x00, 0x03, host_bytes.len() as u8]);
    request.extend_from_slice(host_bytes);
    request.extend_from_slice(&port.to_be_bytes());
    stream
        .write_all(&request)
        .map_err(|err| ProbeError::Transport(err.to_string()))?;

    let mut head = [0u8; 4];
    stream
        .read_exact(&mut head)
        .map_err(|err| ProbeError::Transport(err.to_string()))?;
    if head[0] != 0x05 {
        return Err(ProbeError::Socks(format!("reply version byte was {}", head[0])));
    }
    if head[1] != 0x00 {
        return Err(ProbeError::Socks(format!("reject code {}", head[1])));
    }
    // consume the bound address so the stream is positioned at the payload
    let address_len = match head[3] {
        0x01 => 4,
        0x04 => 16,
        0x03 => {
            let mut len = [0u8; 1];
            stream
                .read_exact(&mut len)
                .map_err(|err| ProbeError::Transport(err.to_string()))?;
            len[0] as usize
        }
        other => return Err(ProbeError::Socks(format!("unknown address type {}", other))),
    };
    let mut bound = vec![0u8; address_len + 2];
    stream
        .read_exact(&mut bound)
        .map_err(|err| ProbeError::Transport(err.to_string()))?;
    Ok(stream)
}

fn http_get_over(mut stream: TcpStream, endpoint: &Endpoint, deadline: Instant) -> Result<String, ProbeError> {
    let request = format!(
        "GET {} HTTP/1.1\r\nHost: {}\r\nAccept: application/json\r\nUser-Agent: LocalEgress/0.1\r\nConnection: close\r\n\r\n",
        endpoint.path,
        endpoint.authority()
    );
    stream
        .write_all(request.as_bytes())
        .map_err(|err| ProbeError::Transport(err.to_string()))?;

    let mut raw = Vec::new();
    let mut chunk = [0u8; 1024];
    loop {
        arm(&stream, deadline)?;
        match stream.read(&mut chunk) {
            Ok(0) => break,
            Ok(read) => {
                raw.extend_from_slice(&chunk[..read]);
                if raw.len() > MAX_BODY {
                    break;
                }
            }
            Err(err) if err.kind() == std::io::ErrorKind::WouldBlock => {
                return Err(ProbeError::Timeout);
            }
            Err(err) if err.kind() == std::io::ErrorKind::TimedOut => {
                return Err(ProbeError::Timeout);
            }
            Err(err) => return Err(ProbeError::Transport(err.to_string())),
        }
    }

    let split = raw
        .windows(4)
        .position(|window| window == b"\r\n\r\n")
        .ok_or_else(|| ProbeError::Payload("response has no header separator".to_string()))?;
    let head = String::from_utf8_lossy(&raw[..split]).to_string();
    let mut lines = head.lines();
    let status_line = lines.next().unwrap_or_default();
    let status: u16 = status_line
        .split_whitespace()
        .nth(1)
        .and_then(|code| code.parse().ok())
        .ok_or_else(|| ProbeError::Payload(format!("status line could not be parsed: {status_line}")))?;
    if status != 200 {
        return Err(ProbeError::Status(status));
    }
    let chunked = head
        .to_ascii_lowercase()
        .contains("transfer-encoding: chunked");
    let body = &raw[split + 4..];
    if chunked {
        decode_chunked(body)
    } else {
        Ok(String::from_utf8_lossy(body).into_owned())
    }
}

/// Enough of RFC 9112 chunked framing for a one-shot JSON body.
fn decode_chunked(body: &[u8]) -> Result<String, ProbeError> {
    let mut out = Vec::new();
    let mut rest = body;
    loop {
        let line_end = rest
            .windows(2)
            .position(|window| window == b"\r\n")
            .ok_or_else(|| ProbeError::Payload("truncated chunk header".to_string()))?;
        let size_text = String::from_utf8_lossy(&rest[..line_end]);
        let size_text = size_text.split(';').next().unwrap_or("").trim();
        let size = usize::from_str_radix(size_text, 16)
            .map_err(|_| ProbeError::Payload("illegal chunk length".to_string()))?;
        rest = &rest[line_end + 2..];
        if size == 0 {
            break;
        }
        if rest.len() < size {
            return Err(ProbeError::Payload("truncated chunk data".to_string()));
        }
        out.extend_from_slice(&rest[..size]);
        rest = &rest[size..];
        if rest.starts_with(b"\r\n") {
            rest = &rest[2..];
        }
        if out.len() > MAX_BODY {
            break;
        }
    }
    Ok(String::from_utf8_lossy(&out).into_owned())
}

fn remaining(deadline: Instant) -> Result<Duration, ProbeError> {
    let left = deadline.saturating_duration_since(Instant::now());
    if left.is_zero() {
        Err(ProbeError::Timeout)
    } else {
        Ok(left)
    }
}

fn arm(stream: &TcpStream, deadline: Instant) -> Result<(), ProbeError> {
    let left = remaining(deadline)?;
    stream
        .set_read_timeout(Some(left))
        .map_err(|err| ProbeError::Transport(err.to_string()))?;
    stream
        .set_write_timeout(Some(left))
        .map_err(|err| ProbeError::Transport(err.to_string()))
}

/// Resolve `host:port` for a caller that only has strings (the command layer).
pub fn resolve(host: &str, port: u16) -> Result<SocketAddr, ProbeError> {
    let mut addrs = (host, port)
        .to_socket_addrs()
        .map_err(|err| ProbeError::Transport(err.to_string()))?;
    addrs
        .next()
        .ok_or_else(|| ProbeError::Transport("address did not resolve".to_string()))
}

// ---------------------------------------------------------------------------
// negative cache
// ---------------------------------------------------------------------------

/// Remembers recent failures so a broken upstream is probed once, not once per refresh.
#[derive(Debug, Clone)]
pub struct NegativeCache {
    ttl: Duration,
    entries: HashMap<String, Instant>,
}

impl NegativeCache {
    pub fn new(ttl: Duration) -> Self {
        Self { ttl, entries: HashMap::new() }
    }

    pub fn ttl(&self) -> Duration {
        self.ttl
    }

    /// `Some(remaining)` while a recorded failure is still inside the window.
    pub fn remaining(&self, key: &str, now: Instant) -> Option<Duration> {
        let at = *self.entries.get(key)?;
        let elapsed = now.saturating_duration_since(at);
        if elapsed >= self.ttl {
            return None;
        }
        Some(self.ttl - elapsed)
    }

    pub fn record(&mut self, key: &str, now: Instant) {
        self.entries.insert(key.to_string(), now);
        // Bounded: only a handful of keys exist, but an expired entry is garbage either way.
        self.entries
            .retain(|_, at| now.saturating_duration_since(*at) < self.ttl);
    }

    pub fn clear(&mut self, key: &str) {
        self.entries.remove(key);
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{BufRead, BufReader};
    use std::net::TcpListener;
    use std::thread;

    fn now() -> Instant {
        Instant::now()
    }

    // ------------------------------------------------------------------ parsing

    #[test]
    fn parse_payload_reads_json_and_plain_text() {
        let probe = parse_payload(r#"{"status":"success","countryCode":"sg","query":"203.0.113.7"}"#)
            .expect("json");
        assert_eq!(probe.ip, "203.0.113.7");
        assert_eq!(probe.country, "SG", "the country code is normalised to upper case");

        let probe = parse_payload("198.51.100.9\n").expect("bare address");
        assert_eq!(probe.ip, "198.51.100.9");
        assert!(probe.country.is_empty());

        assert!(parse_payload(r#"{"status":"fail","message":"private range"}"#).is_none());
        assert!(parse_payload("not an address").is_none());
        assert!(parse_payload("").is_none());
        assert!(parse_payload(r#"{"query":"999.1.1.1"}"#).is_none(), "not an IPv4 address");
    }

    #[test]
    fn parse_payload_reads_ipv6_answers() {
        // T1.1 samples, all taken from what the three echo services answer over HTTPS (2026-12-29):
        // `v6.ident.me` and `api6.ipify.org` a bare address, `ipv6.icanhazip.com` a bare address plus \n,
        // `ipwho.is` style JSON for the structured form.
        let probe = parse_payload("2607:6bc0::10\n").expect("bare v6");
        assert_eq!(probe.ip, "2607:6bc0::10");
        assert!(probe.country.is_empty());

        let probe = parse_payload(r#"{"ip":"2607:6bc0::10","country_code":"SG"}"#).expect("json v6");
        assert_eq!(probe.ip, "2607:6bc0::10");
        assert_eq!(probe.country, "SG");

        // A service that answers with the URL form must not keep the brackets in the address.
        let probe = parse_payload("[2001:4860:4860::8888]\r\n").expect("bracketed v6");
        assert_eq!(probe.ip, "2001:4860:4860::8888");

        // Prose with the address inside it, the shape `ipv6-test.com` uses.
        let probe = parse_payload("Your IPv6 address is 2001:db8:85a3::8a2e:370:7334 \u{2713}\n")
            .expect("prose v6");
        assert_eq!(probe.ip, "2001:db8:85a3::8a2e:370:7334");

        // Truncated, time stamps and CSS colours are not addresses: no invented answer.
        assert!(parse_payload("2001:db8:").is_none(), "a trailing single colon is not an address");
        assert!(parse_payload("12:30:45").is_none(), "a time stamp is not an address");
        assert!(parse_payload("color:#eee").is_none(), "a colour is not an address");
    }

    #[test]
    fn a_doh_aaaa_body_yields_the_v6_answers_only() {
        // Verbatim shape of `dns.google/resolve?name=ipv6.icanhazip.com&type=AAAA` (2026-12-29, through the
        // upstream): the AAAA `data` strings are what P2 pins its connection to.
        let body = r#"{"Status":0,"TC":false,"RD":true,"RA":true,"AD":true,
            "Question":[{"name":"ipv6.icanhazip.com.","type":28}],
            "Answer":[{"name":"ipv6.icanhazip.com.","type":28,"TTL":300,"data":"2606:4700::6810:b8f1"},
                      {"name":"ipv6.icanhazip.com.","type":28,"TTL":300,"data":"2606:4700::6810:b9f1"}]}"#;
        let answers = aaaa_from_doh_json(body).expect("aaaa");
        assert_eq!(answers.len(), 2);
        assert_eq!(answers[0].to_string(), "2606:4700::6810:b8f1");

        // A name with no AAAA (NXDOMAIN or an empty answer) is a reason, not an empty pin.
        assert_eq!(
            failure_code(&aaaa_from_doh_json(r#"{"Status":0,"Question":[]}"#).unwrap_err()),
            "payload:doh-no-aaaa"
        );
        assert_eq!(
            failure_code(&aaaa_from_doh_json(r#"{"Status":3,"Answer":[]}"#).unwrap_err()),
            "payload:doh-status:3"
        );
        // An A record must never be pinned as a v6 answer.
        assert!(
            aaaa_from_doh_json(r#"{"Status":0,"Answer":[{"type":1,"data":"198.18.0.116"}]}"#).is_err()
        );
    }

    #[test]
    fn an_html_answer_is_tagged_not_mined() {
        // The 2.3.0 field line read `payload:response_could_not_be_parsed:_response_h` — half a word. The tag
        // replaces it, and a page is never mined for an address even when one appears in its markup.
        let page = "<!DOCTYPE html><html><body>301 moved; 2607:6bc0::10</body></html>";
        assert_eq!(payload_tag(page), "html");
        assert_eq!(payload_tag(""), "empty");
        assert_eq!(payload_tag("some prose"), "unparsed");

        let err = ProbeError::Payload(payload_tag(page).to_string());
        assert_eq!(failure_code(&err), "payload:html");
        assert_eq!(failure_code(&ProbeError::Status(301)), "http-301");
        assert_eq!(failure_code(&ProbeError::Timeout), "timeout");
        assert!(failure_code(&ProbeError::Transport("No route to host".to_string()))
            .starts_with("transport:No-route-to-host"));
    }

    #[test]
    fn parse_payload_reads_the_domestic_services_answers() {
        // `ip.3322.net`: a bare address, possibly with a trailing newline and nothing else.
        let probe = parse_payload("203.0.113.7\r\n").expect("3322");
        assert_eq!(probe.ip, "203.0.113.7");

        // `myip.ipip.net`: Chinese prose around the address.
        let prose = "current IP: 203.0.113.7  from: China Hunan Changsha  Telecom | data one\n";
        let probe = parse_payload(prose).expect("ipip");
        assert_eq!(probe.ip, "203.0.113.7", "the address is extracted from the prose");
        assert!(probe.country.is_empty(), "a region string is not a country code");

        // A sentence with an unrelated number first must not be mistaken for the address.
        assert!(parse_payload("service time December 2026").is_none());
    }

    #[test]
    fn the_direct_endpoints_are_domestic_and_ordered() {
        let endpoints = domestic_endpoints();
        assert_eq!(endpoints.len(), 2);
        assert_eq!(endpoints[0].host, "ip.3322.net");
        assert_eq!(endpoints[1].host, "myip.ipip.net");
        // The regression this list exists for: `ip-api.com` sits behind MATCH,PROXY, so it can never be the
        // source of the *direct* address.
        assert!(endpoints.iter().all(|endpoint| endpoint.host != Endpoint::default().host));
    }

    #[test]
    fn fetch_direct_any_falls_through_a_dead_endpoint() {
        let good = serve_once(200, "203.0.113.7\n");
        // A closed port first: the first service is down, the second must still answer.
        let closed = {
            let listener = TcpListener::bind(("127.0.0.1", 0)).expect("bind");
            let port = listener.local_addr().expect("addr").port();
            drop(listener);
            port
        };
        let endpoints = vec![
            Endpoint::new("127.0.0.1", closed, "/"),
            Endpoint::new("127.0.0.1", good, "/"),
        ];
        let probe = fetch_direct_any(&endpoints, Duration::from_secs(2)).expect("second answers");
        assert_eq!(probe.ip, "203.0.113.7");

        let nothing = vec![Endpoint::new("127.0.0.1", closed, "/")];
        assert!(fetch_direct_any(&nothing, Duration::from_millis(200)).is_err());
    }

    // ------------------------------------------------------------------ direct

    /// A one-shot HTTP server: answers every request with the given status/body.
    fn serve_once(status: u16, body: &'static str) -> u16 {
        let listener = TcpListener::bind(("127.0.0.1", 0)).expect("bind");
        let port = listener.local_addr().expect("addr").port();
        thread::spawn(move || {
            if let Ok((mut stream, _)) = listener.accept() {
                let mut reader = BufReader::new(stream.try_clone().expect("clone"));
                let mut line = String::new();
                while let Ok(read) = reader.read_line(&mut line) {
                    if read == 0 || line == "\r\n" {
                        break;
                    }
                    line.clear();
                }
                let response = format!(
                    "HTTP/1.1 {status} X\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                let _ = stream.write_all(response.as_bytes());
            }
        });
        port
    }

    #[test]
    fn direct_probe_reads_a_loopback_endpoint_without_a_proxy() {
        let port = serve_once(200, r#"{"status":"success","countryCode":"SG","query":"203.0.113.7"}"#);
        let endpoint = Endpoint::new("127.0.0.1", port, "/json");
        let probe = fetch_direct(&endpoint, Duration::from_secs(2)).expect("direct probe");
        assert_eq!(probe.ip, "203.0.113.7");
        assert_eq!(probe.country, "SG");
    }

    /// Two probes must be two connections: a reused socket would answer from the path it was opened on,
    /// which after a preset switch is the previous route.
    #[test]
    fn every_direct_probe_opens_its_own_connection() {
        let listener = TcpListener::bind(("127.0.0.1", 0)).expect("bind");
        let port = listener.local_addr().expect("addr").port();
        let accepted = std::sync::Arc::new(std::sync::atomic::AtomicU32::new(0));
        let counter = std::sync::Arc::clone(&accepted);
        thread::spawn(move || {
            for incoming in listener.incoming() {
                let Ok(mut stream) = incoming else { return };
                counter.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                let mut reader = BufReader::new(stream.try_clone().expect("clone"));
                let mut line = String::new();
                while let Ok(read) = reader.read_line(&mut line) {
                    if read == 0 || line == "\r\n" {
                        break;
                    }
                    line.clear();
                }
                let body = r#"{"query":"203.0.113.7"}"#;
                let response = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{body}",
                    body.len()
                );
                let _ = stream.write_all(response.as_bytes());
            }
        });
        let endpoint = Endpoint::new("127.0.0.1", port, "/");
        for _ in 0..3 {
            let probe = fetch_direct(&endpoint, Duration::from_secs(2)).expect("probe");
            assert_eq!(probe.ip, "203.0.113.7");
        }
        // Give the last accept a moment to land before counting.
        thread::sleep(Duration::from_millis(150));
        assert_eq!(
            accepted.load(std::sync::atomic::Ordering::SeqCst),
            3,
            "three probes, three connections: no socket is reused"
        );
    }

    #[test]
    fn a_non_200_status_is_reported_as_a_status_error() {
        let port = serve_once(503, "{}");
        let endpoint = Endpoint::new("127.0.0.1", port, "/json");
        let error = fetch_direct(&endpoint, Duration::from_secs(2)).expect_err("503");
        assert_eq!(error, ProbeError::Status(503));
    }

    // ------------------------------------------------------------------ socks5

    /// A SOCKS5 server that performs the greeting, accepts CONNECT, then replays `body` as an HTTP 200
    /// from the "origin" — enough to prove the client speaks the protocol and reads what it gets back.
    fn serve_socks5(body: &'static str, reply_code: u8) -> u16 {
        let listener = TcpListener::bind(("127.0.0.1", 0)).expect("bind");
        let port = listener.local_addr().expect("addr").port();
        thread::spawn(move || {
            let Ok((mut stream, _)) = listener.accept() else { return };
            let mut greeting = [0u8; 3];
            if stream.read_exact(&mut greeting).is_err() {
                return;
            }
            let _ = stream.write_all(&[0x05, 0x00]);

            // request head: version, cmd, rsv, atyp
            let mut head = [0u8; 4];
            if stream.read_exact(&mut head).is_err() {
                return;
            }
            assert_eq!(head[3], 0x03, "domain address type");
            let mut length = [0u8; 1];
            let _ = stream.read_exact(&mut length);
            let mut host = vec![0u8; length[0] as usize];
            let _ = stream.read_exact(&mut host);
            let mut port = [0u8; 2];
            let _ = stream.read_exact(&mut port);
            assert_eq!(head[1], 0x01, "CONNECT");
            assert_eq!(&host, b"127.0.0.1".as_slice());

            if reply_code != 0 {
                let _ = stream.write_all(&[0x05, reply_code, 0x00, 0x01, 127, 0, 0, 1, 0, 0]);
                return;
            }
            let _ = stream.write_all(&[0x05, 0x00, 0x00, 0x01, 127, 0, 0, 1, 0x1f, 0x90]);

            let mut request = BufReader::new(stream.try_clone().expect("clone"));
            let mut line = String::new();
            while let Ok(read) = request.read_line(&mut line) {
                if read == 0 || line == "\r\n" {
                    break;
                }
                line.clear();
            }
            let response = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
            let _ = stream.write_all(response.as_bytes());
        });
        port
    }

    #[test]
    fn socks5_probe_tunnels_and_returns_the_exit_address() {
        let origin = serve_socks5(r#"{"query":"198.51.100.44","countryCode":"JP"}"#, 0);
        let proxy = SocketAddr::from(([127, 0, 0, 1], origin));
        let probe = fetch_via_socks5(
            proxy,
            &Endpoint::new("127.0.0.1", 80, "/json"),
            Duration::from_secs(2),
        )
        .expect("socks5 probe");
        assert_eq!(probe.ip, "198.51.100.44");
        assert_eq!(probe.country, "JP");
    }

    #[test]
    fn a_refused_socks5_request_is_an_error_not_an_empty_answer() {
        let origin = serve_socks5("{}", 0x05);
        let proxy = SocketAddr::from(([127, 0, 0, 1], origin));
        let error = fetch_via_socks5(
            proxy,
            &Endpoint::new("127.0.0.1", 80, "/json"),
            Duration::from_secs(2),
        )
        .expect_err("refused");
        match error {
            ProbeError::Socks(detail) => assert!(detail.contains('5'), "{detail}"),
            other => panic!("expected a socks error, got {other:?}"),
        }
    }

    #[test]
    fn chunked_bodies_are_decoded() {
        let body = b"5\r\n{\"que\r\n10\r\nry\":\"1.1.1.1\"}\r\n0\r\n\r\n";
        let text = decode_chunked(body).expect("chunked");
        assert_eq!(parse_payload(&text).map(|p| p.ip), Some("1.1.1.1".to_string()));
    }

    // ------------------------------------------------------------------ http proxy handshake

    /// A plain local web endpoint that answers every request with the given status and an HTML body.
    /// This models an HTTP.sys / app REST port: it speaks HTTP, but it is not a proxy.
    fn serve_plain_http(status: u16, body: &'static str) -> u16 {
        let listener = TcpListener::bind(("127.0.0.1", 0)).expect("bind");
        let port = listener.local_addr().expect("addr").port();
        thread::spawn(move || {
            for incoming in listener.incoming() {
                let Ok(mut stream) = incoming else { return };
                let mut reader = BufReader::new(stream.try_clone().expect("clone"));
                let mut line = String::new();
                while let Ok(read) = reader.read_line(&mut line) {
                    if read == 0 || line == "\r\n" {
                        break;
                    }
                    line.clear();
                }
                let response = format!(
                    "HTTP/1.1 {status} X\r\nContent-Type: text/html\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                let _ = stream.write_all(response.as_bytes());
            }
        });
        port
    }

    #[test]
    fn plain_http_endpoints_do_not_pass_the_proxy_handshake() {
        let cases = [
            (400, "<html>bad request</html>"),
            (404, "<html>not found</html>"),
            (405, "<html>method not allowed</html>"),
            (501, "<html>not implemented</html>"),
            (200, "<html>hello nvcontainer</html>"),
        ];
        for (status, body) in cases {
            let port = serve_plain_http(status, body);
            // The HTTP-kind handshake must reject every non-tunnel answer, including a 200 HTML page.
            let http = handshake_kind(UpstreamKind::Http, "127.0.0.1", port, Duration::from_secs(2));
            assert!(http.is_err(), "status {status} must not look like a proxy");
            // Sweep level: neither SOCKS5 nor HTTP answers a real handshake, so the port is dropped.
            assert!(
                probe_kind("127.0.0.1", port, Duration::from_secs(2)).is_none(),
                "plain HTTP port {port} must not become a follow candidate"
            );
        }
    }

    #[test]
    fn a_connect_200_is_accepted_as_an_http_proxy() {
        let listener = TcpListener::bind(("127.0.0.1", 0)).expect("bind");
        let port = listener.local_addr().expect("addr").port();
        thread::spawn(move || {
            for incoming in listener.incoming() {
                let Ok(mut stream) = incoming else { return };
                let mut reader = BufReader::new(stream.try_clone().expect("clone"));
                let mut line = String::new();
                while let Ok(read) = reader.read_line(&mut line) {
                    if read == 0 || line == "\r\n" {
                        break;
                    }
                    line.clear();
                }
                let response = "HTTP/1.1 200 Connection established\r\nContent-Length: 0\r\nConnection: close\r\n\r\n";
                let _ = stream.write_all(response.as_bytes());
            }
        });
        let answer = handshake_kind(UpstreamKind::Http, "127.0.0.1", port, Duration::from_secs(2))
            .expect("200 tunnel is accepted");
        assert_eq!(answer.kind, UpstreamKind::Http);
        let swept = probe_kind("127.0.0.1", port, Duration::from_secs(2));
        assert_eq!(swept.as_ref().map(|a| a.kind), Some(UpstreamKind::Http));
    }

    // ------------------------------------------------------------------ cache

    #[test]
    fn negative_cache_holds_a_failure_for_thirty_minutes() {
        let mut cache = NegativeCache::new(NEGATIVE_TTL);
        let start = now();
        cache.record("proxy", start);
        assert_eq!(cache.remaining("proxy", start), Some(NEGATIVE_TTL));
        assert_eq!(
            cache.remaining("proxy", start + Duration::from_secs(29 * 60)),
            Some(Duration::from_secs(60))
        );
        assert_eq!(cache.remaining("proxy", start + NEGATIVE_TTL), None, "expired");
        assert_eq!(cache.remaining("direct", start), None, "per-key");
        assert!(!cache.is_empty());
        cache.clear("proxy");
        assert!(cache.is_empty());
    }
}
