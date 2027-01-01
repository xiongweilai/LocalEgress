//! `bin\mihomo\config.generated.yaml` — the config the core is actually started with.
//!
//! Contract: `docs\contract-spec.md` §6 (TUN / interface pinning) and §2 (`rules`). The reference is
//! `Core.cs` `Renderer.Render` (1.1.7); this module reproduces its output line for line, because the
//! difference between "the same config" and "a config that looks similar" is measured in outages.
//!
//! The three rule layers are kept in the shipped order and must stay that way:
//!
//! * **L1** — proxy kernel / upstream node IPs go `DIRECT` *before* the QUIC reject, so the tunnel never
//!   swallows its own upstream.
//! * **L2** — `AND,((NETWORK,UDP),(DST-PORT,443)),REJECT` keeps browsers off QUIC and on stable TCP.
//! * **L3** — the Google/Gemini suffixes pinned to the single `PROXY` group, then `GEOSITE,cn` / `GEOIP,CN`,
//!   then the user's custom rules, then `MATCH`.
//!
//! Two things this module refuses to do, both learned from the shipped build:
//!
//! * **Never** emit a controller that listens anywhere but `127.0.0.1`, and never emit an empty secret.
//! * **Never** let a `/32` for the physical gateway into the rule or exclusion list. That entry is the
//!   "poison route": a route for the gateway itself, pointing into the TUN, which kills every DIRECT dial
//!   on the machine while `mihomo -t` still reports the file as valid.
//!
//! [`check`] re-reads the rendered text and asserts those invariants, so a future change to [`render`]
//! fails a unit test instead of shipping a config that quietly breaks the host.

use std::fmt;
use std::net::Ipv4Addr;
use std::path::{Path, PathBuf};

use crate::config::{CoreKind, LocalEgressConfig, RulesPreset, UpstreamConfig};
use crate::fsx::atomic_write;
use crate::rules::{parse_list, CustomRule};

/// TUN route exclusions, identical to `Renderer.BaseExcludeCidrs`. These are why the local gateway can
/// never be captured by the tunnel, whatever else the renderer does.
pub const BASE_EXCLUDE_CIDRS: [&str; 5] =
    ["127.0.0.0/8", "10.0.0.0/8", "172.16.0.0/12", "192.168.0.0/16", "169.254.0.0/16"];

/// The same four `DIRECT` ranges the shipped rule block spells out individually (in this order).
pub const L1_DIRECT_CIDRS: [&str; 4] = ["127.0.0.0/8", "192.168.0.0/16", "10.0.0.0/8", "172.16.0.0/12"];

/// v6.1.5: generic Tailscale/overlay coexistence bypass.
///
/// These are protocol-level constants (RFC 6598 shared space, MagicDNS, the public `ts.net` suffix), not
/// machine-specific values: no adapter name, peer address, or concrete tailnet name is ever written here.
pub const TAILSCALE_CGNAT_CIDR: &str = "100.64.0.0/10";
pub const TAILSCALE_POLICY_DOMAIN: &str = "+.ts.net";
pub const TAILSCALE_RULE_SUFFIX: &str = "ts.net";
pub const TAILSCALE_MAGIC_DNS: &str = "100.100.100.100";

/// Layer 3 pins these to the single `PROXY` group *before* any `GEOSITE,cn` / `GEOIP,CN` rule, so a CN
/// geo match can never drag Gemini traffic direct.
pub const PINNED_PROXY_SUFFIXES: [&str; 4] =
    ["google.com", "googleapis.com", "gstatic.com", "googleusercontent.com"];

/// Layer 2: app-level QUIC is refused so clients fall back to TCP HTTP/2.
pub const QUIC_REJECT: &str = "AND,((NETWORK,UDP),(DST-PORT,443)),REJECT";

/// The top-level `interface-name` comment the shipped build writes when nothing can be pinned.
pub const UNPINNED_COMMENT: &str = "# interface-name: unresolved, relying on tun.auto-detect-interface";

/// What may appear on a `secret:` line in anything printed for a human.
pub const SECRET_MASK: &str = "<secret>";

/// The resolver pair a default install writes into `dns.direct_dns`, used only when a config arrives with
/// that list empty: mihomo rejects `dns.enable: true` with an empty `nameserver`, so there is no such thing
/// as "no DNS configured".
pub const DEFAULT_NAMESERVERS: [&str; 2] = ["223.5.5.5", "119.29.29.29"];

/// Encrypted resolvers for the compat domains, each dialed through the `PROXY` group (`#PROXY`), so a
/// mainland network never falls back to plaintext local DNS or a polluted answer. The traffic these names
/// resolve for still leaves through the existing PROXY rules; only the DNS lookup itself rides the group.
pub const AGENT_COMPAT_DOH: [&str; 2] = [
    "https://1.1.1.1/dns-query#PROXY",
    "https://8.8.8.8/dns-query#PROXY",
];

/// v5.1: what every **non-domestic** name resolves through, i.e. the main `dns.nameserver` list.
///
/// Before this, the main resolvers were plaintext `223.5.5.5 / 119.29.29.29`: every overseas lookup the
/// tunnel carried still left the physical NIC as visible UDP to the carrier (CMNET), and its answer could be
/// the thing that decided whether the agent reached its target at all. These are DoH **literal-IP** endpoints
/// bound to the `PROXY` group, so the query itself rides the tunnel, needs no bootstrap lookup of its own,
/// and can never be answered by a hijacking resolver on port 53. The IP-literal form is deliberate: a DoH
/// hostname would have to be resolved first, which is exactly the plaintext step being removed.
pub const FOREIGN_DOH: [&str; 2] = AGENT_COMPAT_DOH;

/// v5.1: names that must **not** take the overseas DoH path — the domestic ones whose resolution has to stay
/// fast and local. Written as one `nameserver-policy` key (the core accepts a comma-separated domain list),
/// so the file stays short; `+.cn` covers the ccTLD and the list below covers the big `.com` properties that
/// mainland users resolve dozens of times a minute.
///
/// Kept as a constant, not a setting: it is a rendering decision ("do not send these to a resolver abroad"),
/// and `check()` asserts that a plaintext resolver may appear under exactly this key and nowhere else.
pub const DOMESTIC_POLICY_KEY: &str = "+.cn,+.baidu.com,+.bdstatic.com,+.qq.com,+.gtimg.com,+.taobao.com,+.alicdn.com,+.aliyun.com,+.tmall.com,+.jd.com,+.bilibili.com,+.bilivideo.com,+.zhihu.com,+.163.com,+.126.net,+.douyin.com,+.bytedance.com,+.byteimg.com,+.weibo.com,+.sina.com.cn,+.csdn.net,+.lan";

/// Normalize a user-entered compat domain into the mihomo suffix wildcard `+.host`. Accepts `host`,
/// `*.host`, `+.host`; strips a scheme, trailing slash, port or path. Returns `None` for an empty or
/// malformed entry so a typo can never widen the filter onto the whole public suffix space.
fn normalize_agent_domain(raw: &str) -> Option<String> {
    let mut s = raw.trim().to_lowercase();
    if let Some((_, rest)) = s.split_once("://") {
        s = rest.to_string();
    }
    s = s.trim_matches('/').to_string();
    let host = s.split('/').next().unwrap_or_default();
    let host = host.split(':').next().unwrap_or_default().trim_matches('.');
    let host = host.strip_prefix("+.").or_else(|| host.strip_prefix("*.")).unwrap_or(host);
    if host.is_empty() || !host.contains('.') || host.chars().any(|c| c.is_whitespace()) {
        return None;
    }
    Some(format!("+.{host}"))
}

/// The controller the rendered file points at. `Debug` never prints the secret.
#[derive(Clone, PartialEq, Eq)]
pub struct ControllerBinding {
    pub port: u16,
    pub secret: String,
}

impl ControllerBinding {
    pub fn new(port: u16, secret: impl Into<String>) -> Self {
        Self { port, secret: secret.into() }
    }
}

impl fmt::Debug for ControllerBinding {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ControllerBinding")
            .field("port", &self.port)
            .field("secret", &format_args!("{SECRET_MASK} ({} chars)", self.secret.chars().count()))
            .finish()
    }
}

/// Everything the renderer needs that is not in `localegress.json`.
pub struct RenderInput<'a> {
    pub cfg: &'a LocalEgressConfig,
    /// Adapter to pin as the physical egress. Already validated against the live adapter table by the
    /// caller; an empty string means "leave mihomo on auto-detect".
    pub outbound_interface: &'a str,
    /// CIDRs of the upstream's node hosts, discovered at startup.
    pub node_exclude_cidrs: &'a [String],
    /// Gateway of the physical default route, when it could be read. Only used to refuse the poison route.
    pub gateway: Option<Ipv4Addr>,
    /// `Some` when `controller.enabled`; the file then carries the loopback endpoint and the secret.
    pub controller: Option<&'a ControllerBinding>,
}

impl<'a> RenderInput<'a> {
    pub fn new(cfg: &'a LocalEgressConfig) -> Self {
        Self {
            cfg,
            outbound_interface: "",
            node_exclude_cidrs: &[],
            gateway: None,
            controller: None,
        }
    }
}

/// The rendered file plus what had to be left out of it.
#[derive(Clone)]
pub struct Rendered {
    /// The YAML. Contains the controller secret — never print, log or diff this field.
    pub yaml: String,
    /// The adapter written into `interface-name`; `None` when the file relies on auto-detect.
    pub pinned: Option<String>,
    /// Node CIDRs the poison-route guard refused, so the caller can say so instead of hiding it.
    pub dropped: Vec<String>,
    /// Things the file cannot express (legacy rule types, unusable names), for the log and the UI.
    pub warnings: Vec<String>,
}

impl Rendered {
    pub fn path_lines(&self) -> usize {
        self.yaml.lines().count()
    }

    /// The digest a human may look at: same text, secret replaced.
    pub fn masked(&self) -> String {
        mask(&self.yaml)
    }
}

/// `Debug` must be safe to drop into a log line, so the YAML (and the secret inside it) is never printed.
impl fmt::Debug for Rendered {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Rendered")
            .field("lines", &self.path_lines())
            .field("bytes", &self.yaml.len())
            .field("pinned", &self.pinned)
            .field("dropped", &self.dropped)
            .field("warnings", &self.warnings)
            .finish()
    }
}

/// Replace every secret value with [`SECRET_MASK`]. Used for `--dry-run`, diagnostics and the UI.
pub fn mask(yaml: &str) -> String {
    let mut out = String::with_capacity(yaml.len());
    for line in yaml.lines() {
        if line.trim_start().starts_with("secret:") {
            let indent = &line[..line.len() - line.trim_start().len()];
            out.push_str(indent);
            out.push_str(&format!("secret: \"{SECRET_MASK}\"\n"));
        } else {
            out.push_str(line);
            out.push('\n');
        }
    }
    out
}

/// Render the config, then assert the invariants on the result.
///
/// The check is not a second opinion: the caller must not write a file that fails it, so a violation is
/// returned as an error rather than logged.
pub fn render_checked(input: &RenderInput<'_>) -> Result<Rendered, Vec<String>> {
    let rendered = render(input);
    let violations = check(&rendered.yaml);
    if violations.is_empty() {
        Ok(rendered)
    } else {
        Err(violations)
    }
}

/// Render the YAML. Pure: no file, no syscall, no adapter lookup.
pub fn render(input: &RenderInput<'_>) -> Rendered {
    let cfg = input.cfg;
    let mut warnings: Vec<String> = Vec::new();
    let mut dropped: Vec<String> = Vec::new();
    let mut out = String::with_capacity(4096);

    out.push_str("mode: rule\n");
    out.push_str(&format!("ipv6: {}\n", boolean(cfg.ip.ipv6)));
    out.push_str("log-level: warning\n");

    // The physical egress pin. `mihomo -t` cannot see a wrong name: it passes, and then every DIRECT dial
    // fails with "interface not found". An unusable name is therefore treated like no name at all.
    let pinned = sanitise_interface(input.outbound_interface);
    if let Some(name) = &pinned {
        out.push_str(&format!("interface-name: \"{name}\"\n"));
    } else {
        if !input.outbound_interface.trim().is_empty() {
            warnings.push(format!(
                "outbound interface {:?} cannot be written to YAML; falling back to auto-detect",
                input.outbound_interface
            ));
        }
        out.push_str(UNPINNED_COMMENT);
        out.push('\n');
    }

    if let Some(binding) = input.controller {
        // Loopback only. A controller reachable from the LAN is a remote control channel for the whole
        // machine's traffic, which is exactly what the contract's invariant 1 forbids.
        out.push_str(&format!("external-controller: 127.0.0.1:{}\n", binding.port));
        out.push_str(&format!("secret: \"{}\"\n", yaml_escape(&binding.secret)));
        if binding.secret.is_empty() {
            warnings.push("controller enabled without a secret; the record is unusable".to_string());
        }
    }
    // Kept even with the controller on: `always` resolves the owning process of every connection on a
    // whole-machine TUN for one extra column, and costs CPU and latency on all traffic.
    out.push_str("find-process-mode: strict\n");
    out.push('\n');

    out.push_str("dns:\n");
    out.push_str("  enable: true\n");
    out.push_str(&format!("  ipv6: {}\n", boolean(cfg.ip.ipv6)));
    out.push_str(&format!("  enhanced-mode: {}\n", cfg.dns.mode.as_str()));
    out.push_str(&format!("  fake-ip-range: {}\n", cfg.dns.fake_ip_range));
    out.push_str("  use-hosts: false\n");
    // v5.1: the DNS **dials** follow the rule engine, so a resolver named in `nameserver-policy` can be sent
    // DIRECT or through `PROXY` by the same rules as traffic. Without this, a DoH resolver would be dialed
    // DIRECT on a `cn-direct` preset and fail in a mainland network.
    out.push_str("  respect-rules: true\n");
    // Bootstrap only: the plain IP pair the core may use to reach a DoH endpoint that is named by host. It is
    // never the resolver for a user's name — see `nameserver` below. `config.rs` of the core refuses a TUN
    // DNS that has no usable default upstream, so this block is not optional.
    out.push_str("  default-nameserver:\n");
    for entry in DEFAULT_NAMESERVERS {
        out.push_str(&format!("    - \"{}\"\n", yaml_escape(entry)));
    }
    // Agent compatibility: keep the listed AI/agent domains out of fake-ip, so an agent's SSRF guard does
    // not read the 198.18.x.x fake address as an internal target and block it. These names still resolve
    // through encrypted DoH bound to PROXY (no plaintext local DNS, no polluted answer), and the traffic
    // follows the existing rules unchanged.
    let compat_domains: Vec<String> = if cfg.dns.agent_compat.enabled {
        let mut seen: Vec<String> = Vec::new();
        for raw in cfg.dns.agent_compat.effective_domains() {
            if let Some(norm) = normalize_agent_domain(raw) {
                if !seen.contains(&norm) {
                    seen.push(norm);
                }
            }
        }
        seen
    } else {
        Vec::new()
    };
    // v6.1.5: the RFC 6598 tailnet range is excluded from the TUN route and pinned DIRECT, except for
    // the active core's own fake-IP pool (clash-rs uses 100.99.0.0/16 inside 100.64.0.0/10). The pool is
    // subtracted so TUN routing and fake-IP answers keep working on both cores.
    let tailscale_bypass = tailscale_bypass_cidrs(cfg);

    // Explicitly pin blacklist mode: listed names keep real public IPs and everything else still gets a
    // fake-ip. Stating it keeps the filter's meaning stable even if the core's default mode ever drifts.
    out.push_str("  fake-ip-filter-mode: blacklist\n");
    out.push_str("  fake-ip-filter:\n");
    let mut tailscale_filter_emitted = false;
    for entry in &cfg.dns.fake_ip_filter {
        if entry.trim() == TAILSCALE_POLICY_DOMAIN {
            tailscale_filter_emitted = true;
        }
        out.push_str(&format!("    - \"{}\"\n", yaml_escape(entry)));
    }
    for domain in &compat_domains {
        if domain == TAILSCALE_POLICY_DOMAIN && tailscale_filter_emitted {
            continue;
        }
        if domain == TAILSCALE_POLICY_DOMAIN {
            tailscale_filter_emitted = true;
        }
        out.push_str(&format!("    - \"{}\"\n", yaml_escape(domain)));
    }
    if !tailscale_filter_emitted {
        out.push_str(&format!("    - \"{}\"\n", yaml_escape(TAILSCALE_POLICY_DOMAIN)));
    }
    out.push_str("  nameserver:\n");
    // v5.1: what is **not** domestic resolves through DoH bound to `PROXY` (see [`FOREIGN_DOH`]), so an
    // overseas lookup can no longer reach the carrier as plaintext UDP on 53. mihomo/clash-rs refuse the whole
    // file when `enable: true` and `nameserver` is empty, so the list is a constant, not a config field: a
    // user-supplied resolver can only land in the domestic policy below, where plaintext is the point.
    for entry in FOREIGN_DOH {
        out.push_str(&format!("    - \"{}\"\n", yaml_escape(entry)));
    }
    // The domestic half. `dns.direct_dns` is the user's own resolver list (default `223.5.5.5/119.29.29.29`);
    // it is no longer the main nameserver, it is the answer for the names that must stay local and fast.
    let domestic: Vec<&str> = if cfg.dns.direct_dns.is_empty() {
        warnings.push(
            "dns.direct_dns is empty; the installer defaults 223.5.5.5 / 119.29.29.29 were written instead \
             (mihomo rejects an empty nameserver list)"
                .to_string(),
        );
        DEFAULT_NAMESERVERS.to_vec()
    } else {
        cfg.dns.direct_dns.iter().map(String::as_str).collect()
    };
    out.push_str("  nameserver-policy:\n");
    out.push_str(&format!("    \"{}\":\n", yaml_escape(DOMESTIC_POLICY_KEY)));
    for entry in &domestic {
        out.push_str(&format!("      - \"{}\"\n", yaml_escape(entry)));
    }
    // v6.1.5: MagicDNS stays on the tailnet adapter's resolver, never on 100.99.0.2 or overseas DoH.
    out.push_str(&format!("    \"{}\":\n", yaml_escape(TAILSCALE_POLICY_DOMAIN)));
    out.push_str(&format!("      - \"{}\"\n", yaml_escape(TAILSCALE_MAGIC_DNS)));
    for domain in &compat_domains {
        if domain == TAILSCALE_POLICY_DOMAIN {
            continue;
        }
        out.push_str(&format!("    \"{}\":\n", yaml_escape(domain)));
        for doh in AGENT_COMPAT_DOH {
            out.push_str(&format!("      - \"{}\"\n", doh));
        }
    }
    out.push('\n');

    // Route exclusions: the five base ranges plus the upstream node hosts. The gateway must stay covered
    // by 192.168.0.0/16 (or whichever range holds it); a bare `/32` for it is the poison route.
    let mut dynamic: Vec<String> = Vec::new();
    for raw in input.node_exclude_cidrs {
        match normalise_cidr(raw, input.gateway) {
            Cidr::Keep(text) => {
                if !dynamic.iter().any(|existing| existing == &text) {
                    dynamic.push(text);
                }
            }
            Cidr::DropPoison(text) => dropped.push(format!("{text} (gateway /32 — poison route)")),
            Cidr::DropUnusable(text) => {
                dropped.push(format!("{text} (not usable as a rule: /0, unspecified, or a private host)"))
            }
        }
    }
    dynamic.sort();

    out.push_str("tun:\n");
    // Parity with 1.1.7: the shipped renderer always writes `enable: true`. Pausing takeover is a runtime
    // PATCH (`tun.enable`), not a config edit, so restarting the service restores the tunnel by design.
    out.push_str("  enable: true\n");
    out.push_str(&format!("  stack: {}\n", cfg.tun.stack.as_str()));
    out.push_str(&format!("  interface-name: \"{}\"\n", yaml_escape(&cfg.tun.adapter_name)));
    out.push_str(&format!("  mtu: {}\n", cfg.tun.mtu));
    out.push_str("  dns-hijack:\n");
    for hijack in &cfg.tun.dns_hijack {
        out.push_str(&format!("    - \"{}\"\n", yaml_escape(hijack)));
    }
    out.push_str(&format!("  auto-route: {}\n", boolean(cfg.tun.auto_route)));
    // The pin above wins, the finder is only the fallback when the pin is absent. It never returns the TUN
    // adapter, so the worst case is a fast dial error instead of packets re-entering our own tunnel.
    out.push_str("  auto-detect-interface: true\n");
    out.push_str(&format!("  strict-route: {}\n", boolean(cfg.tun.strict_route)));
    out.push_str("  route-exclude-address:\n");
    for cidr in BASE_EXCLUDE_CIDRS {
        out.push_str(&format!("    - {cidr}\n"));
    }
    for cidr in &tailscale_bypass {
        out.push_str(&format!("    - {cidr}\n"));
    }
    for cidr in &dynamic {
        out.push_str(&format!("    - {cidr}\n"));
    }
    out.push('\n');

    out.push_str("proxies:\n");
    append_proxy(&mut out, "Upstream", &cfg.upstream);
    for (index, fallback) in cfg.upstream.fallbacks.iter().enumerate() {
        let name = format!("Upstream-{}", index + 2);
        append_fallback_proxy(&mut out, &name, fallback);
    }
    out.push('\n');

    out.push_str("proxy-groups:\n");
    out.push_str("  - name: \"PROXY\"\n");
    out.push_str(&format!(
        "    type: {}\n",
        if cfg.upstream.fallbacks.is_empty() { "select" } else { "fallback" }
    ));
    out.push_str("    proxies:\n");
    out.push_str("      - \"Upstream\"\n");
    for index in 0..cfg.upstream.fallbacks.len() {
        out.push_str(&format!("      - \"Upstream-{}\"\n", index + 2));
    }
    if cfg.upstream.fallbacks.is_empty() {
        out.push_str("      - \"DIRECT\"\n");
    } else {
        out.push_str("    url: \"https://www.gstatic.com/generate_204\"\n");
        out.push_str("    interval: 300\n");
    }
    out.push('\n');

    out.push_str("rules:\n");
    // v6.1.5: keep tailnet names and RFC 6598 peers off the proxy and outside the TUN route, while
    // leaving the local core's fake-IP /16 captured by the tunnel (the split above excludes only that /16).
    out.push_str(&format!("  - DOMAIN-SUFFIX,{TAILSCALE_RULE_SUFFIX},DIRECT\n"));
    for cidr in &tailscale_bypass {
        out.push_str(&format!("  - IP-CIDR,{cidr},DIRECT,no-resolve\n"));
    }
    // ---- Layer 1 ---------------------------------------------------------
    for process in &cfg.rules.direct_processes {
        match sanitise_process(process) {
            Some(name) => out.push_str(&format!("  - PROCESS-NAME,{name},DIRECT\n")),
            None => warnings.push(format!(
                "direct_processes entry {process:?} is not a usable image name; skipped"
            )),
        }
    }
    for cidr in &dynamic {
        out.push_str(&format!("  - IP-CIDR,{cidr},DIRECT,no-resolve\n"));
    }
    for cidr in L1_DIRECT_CIDRS {
        out.push_str(&format!("  - IP-CIDR,{cidr},DIRECT,no-resolve\n"));
    }
    // v5.1: the domestic resolvers themselves must leave DIRECT, whatever `respect-rules` decides. An
    // IP-literal dial has no domain for `GEOSITE`, and `GEOIP,CN` cannot answer on an install that has no
    // `country.mmdb` (v5.1 field: 355 `MMDB not available` inside one 11-minute window), so the lookup fell
    // through to `MATCH,PROXY` and a mainland query left through Singapore and timed out.
    for entry in &domestic {
        if entry.parse::<Ipv4Addr>().is_ok() {
            out.push_str(&format!("  - IP-CIDR,{entry}/32,DIRECT,no-resolve\n"));
        }
    }
    // ---- User rules ------------------------------------------------------
    // 2.1.0 ordering: L1 -> custom -> L2 -> L3. After the protection layers, so a user rule can never
    // pull the tunnel's own traffic out of `DIRECT`; before the preset's geo ordering, so a per-process
    // `PROXY` beats `GEOSITE,cn` / `GEOIP,CN` — which is the whole point of the Connections menu.
    append_custom_rules(&mut out, cfg, &mut warnings);
    // ---- Layer 2 ---------------------------------------------------------
    // v5.1: the QUIC reject moved **below** the user's own rules. Above them it also caught the apps the user
    // had just pinned `DIRECT`: `PROCESS-NAME,Doubao.exe,DIRECT` rendered at slot 11 while the UDP/443 reject
    // sat at slot 8, so Doubao's QUIC was dropped before its own rule was ever reached (v5.1 field: messages
    // would not send even once DNS was sane).
    out.push_str(&format!("  - {QUIC_REJECT}\n"));
    // ---- Layer 3 ---------------------------------------------------------
    if cfg.rules.preset == RulesPreset::Direct {
        out.push_str("  - MATCH,DIRECT\n");
    } else {
        if cfg.rules.preset != RulesPreset::BrowserOnly {
            for suffix in PINNED_PROXY_SUFFIXES {
                out.push_str(&format!("  - DOMAIN-SUFFIX,{suffix},PROXY\n"));
            }
        }
        append_traffic_rules(&mut out, cfg, &mut warnings);
        match cfg.rules.preset {
            RulesPreset::CnDirect => {
                out.push_str("  - GEOSITE,cn,DIRECT\n");
                out.push_str("  - GEOIP,CN,DIRECT,no-resolve\n");
            }
            RulesPreset::BrowserOnly => {
                for process in &cfg.rules.proxy_processes {
                    match sanitise_process(process) {
                        Some(name) => out.push_str(&format!("  - PROCESS-NAME,{name},PROXY\n")),
                        None => warnings.push(format!(
                            "proxy_processes entry {process:?} is not a usable image name; skipped"
                        )),
                    }
                }
            }
            _ => {}
        }
        out.push_str(&format!("  - MATCH,{}\n", preset_tail(cfg.rules.preset)));
    }

    Rendered { yaml: out, pinned, dropped, warnings }
}

/// The user's own rules, spliced in between L2 and L3.
///
/// A rendered line carries no trailing newline, so one is added here; without it the next rule lands on the
/// same line (`PROXY  - MATCH,PROXY`). A rule the renderer cannot express becomes a YAML comment plus a
/// warning instead of a silent drop — the file never claims a rule that is not in force.
fn append_custom_rules(out: &mut String, cfg: &LocalEgressConfig, warnings: &mut Vec<String>) {
    for rule in parse_list(&cfg.rules.custom) {
        match rule.yaml_line() {
            Some(line) => {
                out.push_str(&line);
                out.push('\n');
            }
            None => {
                out.push_str(&format!(
                    "  # not rendered (the 1.1.7 renderer does not support {}): {}\n",
                    rule.kind, rule.value
                ));
                warnings.push(format!(
                    "custom rule {} {} cannot be rendered by the 1.1.7 renderer",
                    rule.kind, rule.value
                ));
            }
        }
    }
}

/// The `MATCH` action for a preset, exactly as `Core.cs` decides it.
pub fn preset_tail(preset: RulesPreset) -> &'static str {
    match preset {
        RulesPreset::CnDirect | RulesPreset::Global => "PROXY",
        RulesPreset::Direct | RulesPreset::BrowserOnly => "DIRECT",
    }
}

fn append_proxy(out: &mut String, name: &str, upstream: &UpstreamConfig) {
    out.push_str(&format!("  - name: \"{name}\"\n"));
    out.push_str(&format!("    type: {}\n", upstream.kind.as_str()));
    out.push_str(&format!("    server: \"{}\"\n", yaml_escape(&upstream.host)));
    out.push_str(&format!("    port: {}\n", upstream.port));
    if upstream.kind == crate::config::UpstreamKind::Socks5 {
        out.push_str(&format!("    udp: {}\n", boolean(upstream.udp)));
    }
    if !upstream.username.is_empty() {
        out.push_str(&format!("    username: \"{}\"\n", yaml_escape(&upstream.username)));
        out.push_str(&format!("    password: \"{}\"\n", yaml_escape(&upstream.password_dpapi)));
    }
}

fn append_fallback_proxy(out: &mut String, name: &str, fallback: &crate::config::FallbackUpstream) {
    let kind = fallback.kind.unwrap_or(crate::config::UpstreamKind::Socks5);
    out.push_str(&format!("  - name: \"{name}\"\n"));
    out.push_str(&format!("    type: {}\n", kind.as_str()));
    out.push_str(&format!("    server: \"{}\"\n", yaml_escape(&fallback.host)));
    out.push_str(&format!("    port: {}\n", fallback.port));
    if kind == crate::config::UpstreamKind::Socks5 {
        out.push_str(&format!("    udp: {}\n", boolean(fallback.udp.unwrap_or(true))));
    }
    if !fallback.username.is_empty() {
        out.push_str(&format!("    username: \"{}\"\n", yaml_escape(&fallback.username)));
        out.push_str(&format!("    password: \"{}\"\n", yaml_escape(&fallback.password_dpapi)));
    }
}

/// `rules.traffic_rules[]` — the same criteria and actions `Core.cs` `AppendTrafficRule` emits.
///
/// `action: "profile"` needs a proxy group that this build does not create, so such a rule is named in a
/// warning and skipped rather than pointed at a group that does not exist.
fn append_traffic_rules(out: &mut String, cfg: &LocalEgressConfig, warnings: &mut Vec<String>) {
    for raw in &cfg.rules.traffic_rules {
        let enabled = raw.get("enabled").and_then(serde_json::Value::as_bool).unwrap_or(false);
        if !enabled {
            continue;
        }
        let name = raw.get("name").and_then(serde_json::Value::as_str).unwrap_or("").trim().to_string();
        let action = raw.get("action").and_then(serde_json::Value::as_str).unwrap_or("proxy").trim();
        let action = match action {
            "direct" => "DIRECT",
            "block" => "REJECT",
            "profile" => {
                warnings.push(format!(
                    "traffic rule {} uses a per-profile group; this build renders no profiles, rule skipped",
                    if name.is_empty() { "(unnamed)" } else { &name }
                ));
                continue;
            }
            _ => "PROXY",
        };
        let mut criteria: Vec<String> = Vec::new();
        if let Some(process) = field(raw, "process") {
            match sanitise_process(process) {
                Some(clean) => criteria.push(format!("PROCESS-NAME,{clean}")),
                None => {
                    warnings.push(format!("traffic rule {}: unusable process name", if name.is_empty() { "(unnamed)" } else { &name }));
                    continue;
                }
            }
        }
        if let Some(source) = field(raw, "source_cidr") {
            if !is_safe_cidr(source) {
                warnings.push(format!("traffic rule {}: SRC-IP-CIDR {source:?} refused", if name.is_empty() { "(unnamed)" } else { &name }));
                continue;
            }
            criteria.push(format!("SRC-IP-CIDR,{source}"));
        }
        let target_type = field(raw, "target_type").unwrap_or("");
        if !target_type.is_empty() {
            let target = field(raw, "target").unwrap_or("");
            if target.is_empty() || target.contains(',') || target.contains('\n') {
                warnings.push(format!("traffic rule {}: empty or unusable target", if name.is_empty() { "(unnamed)" } else { &name }));
                continue;
            }
            criteria.push(match target_type {
                "domain" => format!("DOMAIN,{target}"),
                "domain-suffix" => format!("DOMAIN-SUFFIX,{target}"),
                "ip-cidr" if is_safe_cidr(target) => format!("IP-CIDR,{target},no-resolve"),
                "ip-cidr" => {
                    warnings.push(format!("traffic rule {name}: IP-CIDR {target:?} refused"));
                    continue;
                }
                other => {
                    warnings.push(format!("traffic rule {name}: unknown target type {other}"));
                    continue;
                }
            });
        }
        if let Some(ports) = field(raw, "ports") {
            let ports: String = ports.replace(';', ",").replace(' ', "");
            if ports.is_empty() || !ports.chars().all(|c| c.is_ascii_digit() || c == ',' || c == '-') {
                warnings.push(format!("traffic rule {name}: DST-PORT {ports:?} refused"));
                continue;
            }
            criteria.push(format!("DST-PORT,{ports}"));
        }
        if criteria.is_empty() {
            continue;
        }
        if criteria.len() == 1 {
            out.push_str(&format!("  - {},{}\n", criteria[0], action));
        } else {
            out.push_str(&format!("  - AND,(({})),{}\n", criteria.join("),("), action));
        }
    }
}

fn field<'a>(raw: &'a serde_json::Value, key: &str) -> Option<&'a str> {
    raw.get(key).and_then(serde_json::Value::as_str).map(str::trim).filter(|v| !v.is_empty())
}

// ---------------------------------------------------------------------------
// Invariants
// ---------------------------------------------------------------------------

/// Assert the invariants a rendered file must satisfy. Empty result = the file is safe to write.
///
/// Each check names the failure it prevents, so a broken render is diagnosable from the message alone.
pub fn check(yaml: &str) -> Vec<String> {
    let mut violations = Vec::new();
    let lines: Vec<&str> = yaml.lines().collect();

    if !yaml.ends_with('\n') {
        violations.push("file must end with a newline".to_string());
    }
    if let Some(line) = lines.iter().find(|line| has_unspecified_address(line)) {
        violations.push(format!("0.0.0.0 must never appear: {}", line.trim()));
    }

    // controller
    let controller: Vec<&&str> = lines.iter().filter(|line| line.starts_with("external-controller:")).collect();
    match controller.as_slice() {
        [] => {}
        [line] => {
            let value = line.trim().trim_start_matches("external-controller:").trim();
            let loopback = value
                .strip_prefix("127.0.0.1:")
                .and_then(|port| port.parse::<u16>().ok())
                .is_some_and(|port| port > 0);
            if !loopback {
                violations.push(format!("controller must bind 127.0.0.1:<port>, found {value:?}"));
            }
        }
        _ => violations.push("external-controller appears more than once".to_string()),
    }
    for line in &lines {
        if !line.trim_start().starts_with("secret:") {
            continue;
        }
        let value = line.trim().trim_start_matches("secret:").trim().trim_matches('"');
        if value.is_empty() {
            violations.push("secret line is empty".to_string());
        }
    }
    let secrets = lines.iter().filter(|line| line.trim_start().starts_with("secret:")).count();
    match (controller.len(), secrets) {
        (0, 0) | (1, 1) => {}
        (0, _) => violations.push("secret line without a controller endpoint".to_string()),
        (_, 0) => violations.push("controller endpoint without a secret".to_string()),
        (1, n) => violations.push(format!("secret appears {n} times, expected once")),
        (_, _) => violations.push("more than one controller endpoint".to_string()),
    }

    // process finder mode
    let strict = lines.iter().filter(|line| line.trim() == "find-process-mode: strict").count();
    if strict != 1 {
        violations.push(format!("find-process-mode: strict must appear exactly once, found {strict}"));
    }
    if lines.iter().any(|line| line.contains("find-process-mode: always")) {
        violations.push("find-process-mode must never be `always`".to_string());
    }

    // tun fallback finder
    if !lines.iter().any(|line| line.trim() == "auto-detect-interface: true") {
        violations.push("tun.auto-detect-interface: true is required as the fallback".to_string());
    }

    // exclusions
    let mut in_exclude = false;
    let mut excluded: Vec<String> = Vec::new();
    for line in &lines {
        if line.trim() == "route-exclude-address:" {
            in_exclude = true;
            continue;
        }
        if in_exclude {
            if let Some(rest) = line.trim().strip_prefix("- ") {
                let value = rest.trim().trim_matches('"');
                excluded.push(value.to_string());
                if let Some((_, bits)) = value.split_once('/') {
                    if bits == "0" {
                        violations.push(format!("route exclusion {value} covers everything"));
                    }
                }
                if value.starts_with("0.") {
                    violations.push(format!("route exclusion {value} is an unspecified address"));
                }
                continue;
            }
            if !line.trim().is_empty() && !line.starts_with("    ") {
                in_exclude = false;
            }
        }
    }
    for required in BASE_EXCLUDE_CIDRS {
        if !excluded.iter().any(|value| value == required) {
            violations.push(format!("route exclusion {required} is missing"));
        }
    }
    for value in &excluded {
        let Some((_, bits)) = value.split_once('/') else {
            violations.push(format!("route exclusion {value} is not a CIDR"));
            continue;
        };
        if bits == "32" && is_private_host(value.split_once('/').map_or("", |(ip, _)| ip)) {
            violations.push(format!(
                "route exclusion {value} is a single private host (poison route: the gateway would be captured)"
            ));
        }
    }

    // v5.1: `respect-rules: true` and a DoH main resolver cannot be optional any more — a file that lost them
    // is back to plaintext resolution, which is the leak this release is about.
    if !lines.iter().any(|line| line.trim() == "respect-rules: true") {
        violations.push("dns.respect-rules: true is required once the main resolvers are DoH".to_string());
    }
    if let Some(at) = lines.iter().position(|line| line.trim() == "nameserver:") {
        let entries: Vec<&str> = lines[at + 1..]
            .iter()
            .take_while(|line| line.trim().is_empty() || line.starts_with("    "))
            .filter(|line| line.trim_start().starts_with("- "))
            .map(|line| line.trim().trim_start_matches("- ").trim_matches('"'))
            .collect();
        if entries.is_empty() {
            violations.push("nameserver must list at least one resolver".to_string());
        }
        for entry in &entries {
            if !(entry.starts_with("https://") || entry.starts_with("tls://")) {
                violations.push(format!(
                    "main resolver {entry} is plaintext; only nameserver-policy may hold a plain resolver"
                ));
            } else if !entry.contains('#') {
                violations.push(format!(
                    "main resolver {entry} must name its outbound (`#…`) so the rule engine cannot dial it DIRECT"
                ));
            }
        }
    }
    // The bootstrap pair is what a DoH endpoint named by host is reached through; it must exist and must be a
    // literal address (a host there would be a lookup that needs the very resolver it is bootstrapping).
    match lines.iter().position(|line| line.trim() == "default-nameserver:") {
        None => violations.push("dns.default-nameserver is required beside a DoH nameserver".to_string()),
        Some(at) => {
            let bootstrap: Vec<&str> = lines[at + 1..]
                .iter()
                .take_while(|line| line.trim().is_empty() || line.starts_with("    "))
                .filter(|line| line.trim_start().starts_with("- "))
                .map(|line| line.trim().trim_start_matches("- ").trim_matches('"'))
                .collect();
            if bootstrap.is_empty() {
                violations.push("dns.default-nameserver must list at least one literal address".to_string());
            }
            for entry in bootstrap {
                if entry.parse::<std::net::IpAddr>().is_err() {
                    violations.push(format!("dns.default-nameserver entry {entry} is not a literal address"));
                }
            }
        }
    }

    // dns.nameserver-policy (v5.1): an encrypted resolver must name the outbound it dials through, so
    // `respect-rules` can never route a DoH dial DIRECT; a plaintext resolver is allowed only under the one
    // key the renderer itself classifies as domestic, or the single MagicDNS key for the tailnet suffix
    // (v6.1.5), because those names must resolve on the overlay resolver instead of overseas DoH.
    //
    // Every plaintext literal there is also collected: the rule block has to pin it `DIRECT`, or the query
    // itself follows the tail and leaves through the proxy (see the pins in `render`).
    let mut domestic_literals: Vec<String> = Vec::new();
    if let Some(at) = lines.iter().position(|line| line.trim() == "nameserver-policy:") {
        let mut under_domestic_key = false;
        let mut under_tailscale_key = false;
        for line in &lines[at + 1..] {
            if line.trim().is_empty() {
                continue;
            }
            if !line.starts_with("    ") {
                break;
            }
            let trimmed = line.trim();
            if let Some(key) = trimmed.strip_suffix(':') {
                let key = key.trim_matches('"');
                under_domestic_key = key == DOMESTIC_POLICY_KEY;
                under_tailscale_key = key == TAILSCALE_POLICY_DOMAIN;
                continue;
            }
            let Some(entry) = trimmed.strip_prefix("- ") else { continue };
            let entry = entry.trim_matches('"');
            let encrypted = entry.starts_with("https://") || entry.starts_with("tls://");
            if encrypted && !entry.contains('#') {
                violations.push(format!("policy resolver {entry} must be bound to an outbound (`#PROXY`)"));
            }
            if !encrypted && !under_domestic_key && !under_tailscale_key {
                violations.push(format!(
                    "policy resolver {entry} is plaintext outside the domestic block; overseas names must use DoH"
                ));
            }
            if under_tailscale_key && !encrypted && entry != TAILSCALE_MAGIC_DNS {
                violations.push(format!(
                    "policy resolver {entry} under {TAILSCALE_POLICY_DOMAIN} must be {TAILSCALE_MAGIC_DNS}"
                ));
            }
            if under_domestic_key && entry.parse::<Ipv4Addr>().is_ok() {
                domestic_literals.push(entry.to_string());
            }
        }
    }

    // the rule block: order, MATCH last, no private /32 rules
    let Some(rules_at) = lines.iter().position(|line| line.trim() == "rules:") else {
        violations.push("no rules: block".to_string());
        return violations;
    };
    let rules: Vec<&str> = lines[rules_at + 1..]
        .iter()
        .copied()
        .filter(|line| line.trim_start().starts_with("- "))
        .collect();
    if rules.is_empty() {
        violations.push("rules: block is empty".to_string());
        return violations;
    }
    let matches: Vec<&&str> = rules.iter().filter(|line| line.trim_start().starts_with("- MATCH,")).collect();
    if matches.len() != 1 {
        violations.push(format!("MATCH must appear exactly once, found {}", matches.len()));
    } else {
        let last_is_match = rules
            .last()
            .map(|line| line.trim_start().starts_with("- MATCH,"))
            .unwrap_or(false);
        if !last_is_match {
            violations.push("MATCH must be the last rule".to_string());
        }
    }

    // the TUN adapter name, exactly once, quoted
    let tun_names: Vec<&&str> = lines
        .iter()
        .filter(|line| line.starts_with("  interface-name:"))
        .collect();
    if tun_names.len() != 1 {
        violations.push(format!("tun.interface-name must appear exactly once, found {}", tun_names.len()));
    }

    let position = |needle: &str| rules.iter().position(|line| line.contains(needle));
    let quic = position("AND,((NETWORK,UDP),(DST-PORT,443)),REJECT");
    let geosite = position("GEOSITE,cn,DIRECT");
    let geoip = position("GEOIP,CN,DIRECT,no-resolve");
    let first_pin = position("DOMAIN-SUFFIX,google.com,PROXY");
    let node_direct = rules.iter().position(|line| line.contains(",DIRECT,no-resolve") && line.contains("IP-CIDR,127.0.0.0/8"));

    match (node_direct, quic) {
        (Some(l1), Some(l2)) if l1 > l2 => {
            violations.push("layer 1 (node/private DIRECT) must come before the QUIC reject".to_string())
        }
        (None, _) => violations.push("layer 1 private DIRECT rules are missing".to_string()),
        _ => {}
    }
    match (first_pin, geosite) {
        (Some(pin), Some(cn)) if pin > cn => {
            violations.push("the Google/Gemini pins must come before GEOSITE,cn".to_string())
        }
        _ => {}
    }
    match (geosite, geoip) {
        (Some(cn), Some(ip)) if cn > ip => {
            violations.push("GEOSITE,cn must come before GEOIP,CN".to_string())
        }
        _ => {}
    }
    if let (Some(cn), Some(last_match)) = (geosite, rules.iter().rposition(|line| line.contains("- MATCH,"))) {
        if cn > last_match {
            violations.push("GEOSITE,cn must come before MATCH".to_string());
        }
    }

    // v5.1: the QUIC reject sits **below** every per-process `DIRECT`. Above them it dropped the UDP/443 of an
    // app the user had just pinned direct (`PROCESS-NAME,Doubao.exe,DIRECT`), which reads as "the app cannot
    // send anything" and blames the wrong layer.
    if let Some(quic_at) = quic {
        let last_direct_process = rules.iter().rposition(|line| {
            let rule = line.trim_start().trim_start_matches("- ");
            rule.starts_with("PROCESS-NAME,") && rule.ends_with(",DIRECT")
        });
        if last_direct_process.is_some_and(|at| at > quic_at) {
            violations.push(
                "the QUIC reject must come after every PROCESS-NAME …,DIRECT rule".to_string(),
            );
        }
    }

    // v5.1: every plaintext domestic resolver is pinned `DIRECT`, before the geo rules. The pin is what keeps
    // a mainland lookup off the proxy when `GEOIP,CN` cannot answer (no `country.mmdb` in the install).
    for literal in &domestic_literals {
        let pinned = format!("- IP-CIDR,{literal}/32,DIRECT,no-resolve");
        match rules.iter().position(|line| line.trim_start() == pinned) {
            None => violations.push(format!(
                "domestic resolver {literal} is not pinned DIRECT; its query would follow the proxy tail"
            )),
            Some(at) => {
                if geosite.is_some_and(|cn| at > cn) {
                    violations.push(format!(
                        "the DIRECT pin for domestic resolver {literal} must come before GEOSITE,cn"
                    ));
                }
            }
        }
    }

    // v5.1: no IPv6 on the tunnel while `ipv6` is off. A `::/0` route plus a v6 fake-ip pool on a host with no
    // usable IPv6 swallowed every AAAA answer, the core dialled `[2409:…]:443`, and the interface bind failed
    // `os error 10022` — eight seconds per domestic site ("google fine, baidu dead").
    let ipv6_on = lines.iter().any(|line| line.trim() == "ipv6: true");
    if !ipv6_on {
        for (needle, what) in [
            ("::/0", "tun route-address ::/0"),
            ("gateway-v6:", "tun.gateway-v6"),
            ("fake-ip-range6:", "dns.fake-ip-range6"),
        ] {
            if let Some(line) = lines.iter().find(|line| line.contains(needle)) {
                violations.push(format!("{what} must not appear while ipv6 is off: {}", line.trim()));
            }
        }
    }

    for line in &rules {
        let trimmed = line.trim_start().trim_start_matches("- ");
        let Some(rest) = trimmed.strip_prefix("IP-CIDR,") else { continue };
        let cidr = rest.split(',').next().unwrap_or("");
        if !is_safe_cidr(cidr) {
            violations.push(format!("rule {cidr} would route a private host or everything"));
        }
    }

    violations
}

// ---------------------------------------------------------------------------
// Writing
// ---------------------------------------------------------------------------

/// Write the rendered file atomically. Refuses to write a file that fails [`check`].
///
/// The file carries the controller secret in clear text, so its DACL is narrowed to SYSTEM and
/// Administrators right after the replace. A failure there is reported as an error even though the file
/// exists, because "written but readable by every account on the machine" is not a success.
pub fn write(path: &Path, rendered: &Rendered) -> Result<(), RenderError> {
    let violations = check(&rendered.yaml);
    if !violations.is_empty() {
        return Err(RenderError::Invariant { path: path.to_path_buf(), violations });
    }
    atomic_write(path, rendered.yaml.as_bytes()).map_err(|err| RenderError::Io {
        path: path.to_path_buf(),
        detail: err.to_string(),
    })?;
    if let Some(detail) = crate::win::acl::restrict_to_service_if_possible(path) {
        return Err(RenderError::Protect { path: path.to_path_buf(), detail });
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// Assembling the live inputs
// ---------------------------------------------------------------------------

/// The adapter a fresh render should pin, or `""` to leave mihomo on auto-detect.
///
/// Mirrors `Renderer.OutboundInterfaceForMihomo`: the adapter holding the physical default route, refused
/// when it is the TUN itself (that would route the tunnel through the tunnel) or an unusable adapter.
pub fn outbound_interface(cfg: &LocalEgressConfig) -> String {
    egress(cfg).interface
}

/// Where egress actually leaves the machine, and the gateway on the way out.
///
/// Interface and gateway must come from the *same* row: pinning `Ethernet` while taking the tunnel's
/// `198.18.0.2` as "the gateway" would leave the poison-route guard watching the wrong address.
pub struct Egress {
    /// Empty when nothing physical could be identified — the file then relies on auto-detect.
    pub interface: String,
    pub gateway: Option<Ipv4Addr>,
}

pub fn egress(cfg: &LocalEgressConfig) -> Egress {
    let tun = cfg.tun.adapter_name.trim();
    // The forwarding table first: with `auto-route` on, `GetBestRoute2` answers the tunnel's own `/1` row,
    // and pinning that as `interface-name` is precisely the mistake this pin exists to avoid. The physical
    // adapter's `/0` row is still in the table underneath.
    if let Ok(routes) = crate::win::route::internet_routes() {
        if let Some(route) = crate::win::route::pick_egress(&routes, tun, |index| {
            crate::win::adapter::by_index(index).ok().flatten()
        }) {
            if let Ok(Some(adapter)) = crate::win::adapter::by_index(route.interface_index) {
                return Egress { interface: adapter.name, gateway: Some(route.gateway) };
            }
        }
    }
    // Then the plain best route, for the case where the table walk found nothing usable.
    let Ok(Some(route)) = crate::win::route::default_route() else {
        return Egress { interface: String::new(), gateway: None };
    };
    let gateway = Some(route.gateway);
    let Ok(Some(adapter)) = crate::win::adapter::by_index(route.interface_index) else {
        return Egress { interface: String::new(), gateway };
    };
    if !adapter.is_up {
        return Egress { interface: String::new(), gateway };
    }
    if crate::win::route::is_virtual_adapter(&adapter.name, &adapter.description) {
        return Egress { interface: String::new(), gateway };
    }
    if adapter.name.eq_ignore_ascii_case(&cfg.tun.adapter_name) {
        return Egress { interface: String::new(), gateway };
    }
    Egress { interface: adapter.name, gateway }
}

/// `Probes.DiscoverUpstreamNodeCidrs`, to the depth this build can honestly reach: the upstream and its
/// fallbacks are resolved to the addresses the machine would dial, and each becomes a `/32`.
///
/// A hostname that resolves to a CDN address gives one `/32` per answer — the same limitation the shipped
/// discovery has. A loopback upstream needs no entry: `127.0.0.0/8` already covers it.
pub fn node_cidrs(cfg: &LocalEgressConfig) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let mut push = |host: &str, port: u16| {
        let host = host.trim();
        if host.is_empty() || port == 0 {
            return;
        }
        if let Ok(ip) = host.parse::<std::net::IpAddr>() {
            if !ip.is_loopback() && !ip.is_unspecified() {
                out.push(format!("{ip}/32"));
            }
            return;
        }
        if host.eq_ignore_ascii_case("localhost") {
            return;
        }
        if let Ok(address) = crate::probe::resolve(host, port) {
            let ip = address.ip();
            if !ip.is_loopback() && !ip.is_unspecified() {
                out.push(format!("{ip}/32"));
            }
        }
    };
    push(&cfg.upstream.host, cfg.upstream.port);
    for fallback in &cfg.upstream.fallbacks {
        push(&fallback.host, fallback.port);
    }
    out.sort();
    out.dedup();
    out
}

/// Everything the caller needs after preparing a render against a live root.
pub struct RenderSetup {
    pub rendered: Rendered,
    pub controller: Option<ControllerBinding>,
    pub gateway: Option<Ipv4Addr>,
    pub node_cidrs: Vec<String>,
    pub target: PathBuf,
}

/// Discover the live inputs, render, check, and return the result **without writing it**.
///
/// Both the service (at startup) and `LocalEgress.exe render` go through this, so the file that gets
/// written is the same file the lab verifies.
pub fn render_for(paths: &crate::paths::AppPaths, cfg: &LocalEgressConfig) -> Result<RenderSetup, RenderError> {
    // A controller that is switched on without a usable record would render a `secret:` line nobody knows;
    // ensure_record keeps the recorded secret and only creates one when the record is missing or empty.
    let controller = if cfg.controller.enabled {
        let record = crate::controller::ensure_record(&paths.controller_file(), cfg.controller.port)
            .map_err(|err| RenderError::Controller { detail: err.to_string() })?;
        Some(ControllerBinding::new(record.port, record.secret))
    } else {
        None
    };

    let egress = egress(cfg);
    let gateway = egress.gateway;
    let interface = egress.interface;
    let nodes = node_cidrs(cfg);
    let target = paths.generated_config();

    let mut input = RenderInput::new(cfg);
    input.outbound_interface = &interface;
    input.node_exclude_cidrs = &nodes;
    input.gateway = gateway;
    input.controller = controller.as_ref();
    let rendered = render_checked(&input).map_err(|violations| RenderError::Invariant {
        path: target.clone(),
        violations,
    })?;

    Ok(RenderSetup { rendered, controller, gateway, node_cidrs: nodes, target })
}

impl RenderSetup {
    /// Write the prepared file. The check runs again inside [`write`].
    pub fn commit(&self) -> Result<(), RenderError> {
        write(&self.target, &self.rendered)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RenderError {
    Invariant { path: PathBuf, violations: Vec<String> },
    Io { path: PathBuf, detail: String },
    /// The file was written but its DACL could not be narrowed; it may be readable by other accounts.
    Protect { path: PathBuf, detail: String },
    /// The recorded controller cannot be used (non-loopback URL, unreadable record, no secret).
    Controller { detail: String },
}

impl fmt::Display for RenderError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Invariant { path, violations } => {
                write!(f, "refusing to write {}: {}", path.display(), violations.join("; "))
            }
            Self::Io { path, detail } => write!(f, "writing {} failed: {detail}", path.display()),
            Self::Protect { path, detail } => write!(
                f,
                "{} was written but its permissions were not restricted to SYSTEM and Administrators: {detail}",
                path.display()
            ),
            Self::Controller { detail } => write!(f, "controller record unusable: {detail}"),
        }
    }
}

impl std::error::Error for RenderError {}

// ---------------------------------------------------------------------------
// Small helpers
// ---------------------------------------------------------------------------

/// An adapter name is written inside double quotes, so a quote, backslash or control character would end
/// the scalar early. Such a name is unusable rather than "fixed".
fn sanitise_interface(name: &str) -> Option<String> {
    let name = name.trim();
    if name.is_empty() || name.len() > 128 {
        return None;
    }
    if name.chars().any(|c| c == '"' || c == '\\' || c.is_control()) {
        return None;
    }
    Some(name.to_string())
}

/// An image name, held to what a `PROCESS-NAME` rule can carry on one line.
fn sanitise_process(name: &str) -> Option<String> {
    let name = name.trim();
    if name.is_empty() || name.len() > 128 {
        return None;
    }
    if name
        .chars()
        .any(|c| c.is_whitespace() || c == ',' || c == '"' || c == '\'' || c.is_control() || c == '/' || c == '\\')
    {
        return None;
    }
    Some(name.to_string())
}

fn yaml_escape(value: &str) -> String {
    value.replace('\\', "\\\\").replace('"', "\\\"").replace(['\r', '\n'], " ")
}

fn boolean(value: bool) -> &'static str {
    if value {
        "true"
    } else {
        "false"
    }
}

/// v6.1.5: RFC 6598 bypass pieces, minus whichever fake-IP /16 the active core will actually use.
///
/// `render()` runs before [`crate::clashrs::translate`] rewrites mihomo's `198.18.0.1/16` into the fork's
/// `100.99.0.1/16`, so the overlap must be computed against the **effective** pool of `cfg.core`, not just
/// the raw config field. The result is canonical, sorted CIDRs (at most a handful) that cover 100.64.0.0/10
/// without touching the fake-IP pool; if the pool lies outside the range this is simply the whole /10.
fn tailscale_bypass_cidrs(cfg: &LocalEgressConfig) -> Vec<String> {
    let base = parse_ipv4_cidr(TAILSCALE_CGNAT_CIDR).expect("built-in tailnet CIDR is valid");
    let raw_fake = match cfg.core {
        CoreKind::ClashRs => crate::clashrs::FORK_FAKE_IP_RANGE,
        CoreKind::Mihomo => cfg.dns.fake_ip_range.as_str(),
    };
    match parse_ipv4_cidr(raw_fake) {
        Some(hole) => subtract_ipv4_cidr(base, hole),
        None => vec![format_ipv4_cidr(base.0, base.1)],
    }
}

fn parse_ipv4_cidr(text: &str) -> Option<(u32, u8)> {
    let (addr, bits) = text.trim().split_once('/')?;
    let addr: Ipv4Addr = addr.trim().parse().ok()?;
    let bits: u8 = bits.trim().parse().ok()?;
    if bits > 32 {
        return None;
    }
    Some((u32::from(addr) & ipv4_mask(bits), bits))
}

fn ipv4_mask(bits: u8) -> u32 {
    if bits == 0 {
        0
    } else {
        u32::MAX << (32 - bits)
    }
}

fn cidr_range(base: u32, bits: u8) -> (u64, u64) {
    let start = (base & ipv4_mask(bits)) as u64;
    let size = 1u64 << (32 - bits);
    (start, start + size - 1)
}

fn format_ipv4_cidr(base: u32, bits: u8) -> String {
    format!("{}/{}", Ipv4Addr::from(base & ipv4_mask(bits)), bits)
}

fn subtract_ipv4_cidr(base: (u32, u8), hole: (u32, u8)) -> Vec<String> {
    let (hole_start, hole_end) = cidr_range(hole.0, hole.1);
    let mut out = Vec::new();
    fn walk(base: u32, bits: u8, hole_start: u64, hole_end: u64, out: &mut Vec<String>) {
        let (start, end) = cidr_range(base, bits);
        if hole_end < start || hole_start > end {
            out.push(format_ipv4_cidr(base, bits));
            return;
        }
        if hole_start <= start && end <= hole_end {
            return;
        }
        if bits == 32 {
            return;
        }
        let half = 1u32 << (31 - bits);
        walk(base, bits + 1, hole_start, hole_end, out);
        walk(base + half, bits + 1, hole_start, hole_end, out);
    }
    walk(base.0, base.1, hole_start, hole_end, &mut out);
    out
}

enum Cidr {
    Keep(String),
    DropPoison(String),
    DropUnusable(String),
}

/// Decide what to do with one discovered node CIDR.
///
/// A `/32` for the physical gateway is the poison route: it names the gateway itself and, wherever it is
/// installed, sends the host's only way out through the tunnel. It is dropped — and reported, never
/// silently. A `/32` for any other private host is dropped for the same reason the base exclusions exist:
/// it is already covered by `192.168.0.0/16` (or `10/8`, `172.16/12`) and a bare `/32` there only narrows
/// a range that the tunnel must never touch.
fn normalise_cidr(raw: &str, gateway: Option<Ipv4Addr>) -> Cidr {
    let text = raw.trim();
    if text.is_empty() {
        return Cidr::DropUnusable(text.to_string());
    }
    let Some((address, bits)) = text.split_once('/') else {
        return Cidr::DropUnusable(text.to_string());
    };
    if let Ok(ip) = address.parse::<Ipv4Addr>() {
        let Ok(bits) = bits.parse::<u8>() else {
            return Cidr::DropUnusable(text.to_string());
        };
        if bits == 0 || ip.is_unspecified() || bits > 32 {
            return Cidr::DropUnusable(text.to_string());
        }
        if bits == 32 && Some(ip) == gateway {
            return Cidr::DropPoison(text.to_string());
        }
        if bits == 32 && is_private_ipv4(ip) {
            return Cidr::DropUnusable(text.to_string());
        }
        return Cidr::Keep(format!("{ip}/{bits}"));
    }
    match address.parse::<std::net::Ipv6Addr>() {
        Ok(ip) => match bits.parse::<u8>() {
            Ok(bits) if bits > 0 && bits <= 128 && !ip.is_unspecified() => Cidr::Keep(format!("{ip}/{bits}")),
            _ => Cidr::DropUnusable(text.to_string()),
        },
        Err(_) => Cidr::DropUnusable(text.to_string()),
    }
}

/// A CIDR that is safe to put into a rule: no `/0`, no unspecified address, no private single host.
fn is_safe_cidr(value: &str) -> bool {
    let Some((address, bits)) = value.split_once('/') else {
        return false;
    };
    let Ok(bits) = bits.parse::<u8>() else {
        return false;
    };
    if let Ok(ip) = address.parse::<Ipv4Addr>() {
        if bits == 0 || bits > 32 || ip.is_unspecified() {
            return false;
        }
        return !(bits == 32 && is_private_ipv4(ip));
    }
    match address.parse::<std::net::Ipv6Addr>() {
        Ok(ip) => bits > 0 && bits <= 128 && !ip.is_unspecified(),
        Err(_) => false,
    }
}

fn is_private_host(address: &str) -> bool {
    address.parse::<Ipv4Addr>().map(is_private_ipv4).unwrap_or(false)
}

/// True when the line carries the address `0.0.0.0` as a token of its own.
///
/// A plain `contains("0.0.0.0")` would also fire on `10.0.0.0/8`, which is a perfectly good exclusion, so the
/// line is cut on everything that is not part of an address and the tokens are compared exactly.
fn has_unspecified_address(line: &str) -> bool {
    line.split(|c: char| !(c.is_ascii_digit() || c == '.'))
        .any(|token| token == "0.0.0.0")
}

fn is_private_ipv4(ip: Ipv4Addr) -> bool {
    let octets = ip.octets();
    octets[0] == 127
        || octets[0] == 10
        || (octets[0] == 172 && (16..=31).contains(&octets[1]))
        || (octets[0] == 192 && octets[1] == 168)
        || (octets[0] == 169 && octets[1] == 254)
        || ip.is_unspecified()
}

/// The custom rules the renderer will actually emit, for callers that want to show the count.
pub fn rendered_custom_rules(cfg: &LocalEgressConfig) -> (usize, usize) {
    let rules: Vec<CustomRule> = parse_list(&cfg.rules.custom);
    let rendered = rules.iter().filter(|rule| rule.yaml_line().is_some()).count();
    (rendered, rules.len() - rendered)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::{FallbackUpstream, RulesPreset, UpstreamKind};
    use serde_json::json;

    fn sample_cfg() -> LocalEgressConfig {
        let mut cfg = LocalEgressConfig::default();
        cfg.dns.direct_dns = vec!["223.5.5.5".to_string()];
        cfg.dns.fake_ip_filter = vec!["localhost".to_string()];
        cfg
    }

    fn binding() -> ControllerBinding {
        ControllerBinding::new(9090, "0123456789abcdef0123456789abcdef")
    }

    fn render_with<'a>(cfg: &'a LocalEgressConfig, controller: Option<&'a ControllerBinding>) -> Rendered {
        let mut input = RenderInput::new(cfg);
        input.controller = controller;
        render(&input)
    }

    fn rule_lines(rendered: &Rendered) -> Vec<String> {
        let lines: Vec<&str> = rendered.yaml.lines().collect();
        let start = lines.iter().position(|line| *line == "rules:").expect("rules block");
        lines[start + 1..]
            .iter()
            .filter(|line| line.trim_start().starts_with("- "))
            .map(|line| line.trim_start().trim_start_matches("- ").to_string())
            .collect()
    }

    fn route_excludes(rendered: &Rendered) -> Vec<String> {
        let lines: Vec<&str> = rendered.yaml.lines().collect();
        let start = lines.iter().position(|line| line.trim() == "route-exclude-address:").expect("exclude block");
        lines[start + 1..]
            .iter()
            .take_while(|line| line.starts_with("    "))
            .filter_map(|line| line.trim().strip_prefix("- "))
            .map(|line| line.trim_matches('"').to_string())
            .collect()
    }

    #[test]
    fn a_default_config_renders_the_whole_file_in_the_shipped_order() {
        let cfg = sample_cfg();
        let binding = binding();
        let rendered = render_with(&cfg, Some(&binding));
        let yaml = &rendered.yaml;

        assert!(yaml.starts_with("mode: rule\nipv6: false\nlog-level: warning\n"));
        assert!(yaml.contains(UNPINNED_COMMENT));
        assert!(yaml.contains("external-controller: 127.0.0.1:9090"));
        assert!(yaml.contains("secret: \"0123456789abcdef0123456789abcdef\""));
        assert!(yaml.contains("find-process-mode: strict"));
        assert!(yaml.contains("  auto-detect-interface: true"));
        assert!(yaml.contains("  interface-name: \"Meta\""));
        assert!(yaml.contains("    - \"223.5.5.5\""));
        assert!(yaml.contains("    - \"localhost\""));
        assert!(yaml.contains("    - \"any:53\""));

        // section order, as a whole-file property
        let order = ["dns:", "tun:", "proxies:", "proxy-groups:", "rules:"];
        let mut cursor = 0;
        for section in order {
            let at = yaml.find(&format!("\n{section}")).unwrap_or_else(|| panic!("{section} missing"));
            assert!(at > cursor, "{section} is out of order");
            cursor = at;
        }
        assert!(check(yaml).is_empty(), "{:?}", check(yaml));
    }

    /// 2.1.0 ordering: a user rule sits after the L2 protection and before the preset's own geo ordering,
    /// so a per-process `PROXY` set from the Connections menu actually wins over `GEOSITE,cn` / `GEOIP,CN`.
    #[test]
    fn a_custom_process_rule_precedes_the_cn_geo_rules() {
        let mut cfg = sample_cfg();
        cfg.rules.preset = RulesPreset::CnDirect;
        cfg.rules.custom =
            vec![json!({"type": "process", "value": "example.exe", "action": "PROXY"})];
        let rendered = render_with(&cfg, None);
        let rules = rule_lines(&rendered);

        let custom = rules
            .iter()
            .position(|rule| rule == "PROCESS-NAME,example.exe,PROXY")
            .expect("custom rule");
        let quic = rules.iter().position(|rule| rule == QUIC_REJECT).expect("quic reject");
        let geosite = rules.iter().position(|rule| rule == "GEOSITE,cn,DIRECT").expect("geosite");
        let geoip =
            rules.iter().position(|rule| rule == "GEOIP,CN,DIRECT,no-resolve").expect("geoip");

        assert!(custom < quic, "a custom rule must come before the QUIC reject: {rules:?}");
        assert!(custom < geosite, "a custom PROXY must precede GEOSITE,cn: {rules:?}");
        assert!(custom < geoip, "a custom PROXY must precede GEOIP,CN: {rules:?}");
        assert_eq!(rules.last().map(String::as_str), Some("MATCH,PROXY"));
        assert!(check(&rendered.yaml).is_empty(), "{:?}", check(&rendered.yaml));
    }

    #[test]
    fn the_three_rule_layers_keep_their_order_and_match_is_last() {
        let cfg = sample_cfg();
        let rendered = render_with(&cfg, None);
        let rules = rule_lines(&rendered);

        let quic = rules.iter().position(|rule| rule == QUIC_REJECT).expect("quic reject");
        let private = rules
            .iter()
            .position(|rule| rule == "IP-CIDR,127.0.0.0/8,DIRECT,no-resolve")
            .expect("layer 1");
        let pin = rules
            .iter()
            .position(|rule| rule == "DOMAIN-SUFFIX,google.com,PROXY")
            .expect("pinned google");
        let geosite = rules.iter().position(|rule| rule == "GEOSITE,cn,DIRECT").expect("geosite");
        let geoip = rules.iter().position(|rule| rule == "GEOIP,CN,DIRECT,no-resolve").expect("geoip");

        assert!(private < quic, "layer 1 must precede the QUIC reject");
        assert!(quic < pin, "layer 2 must precede the pins");
        assert!(pin < geosite, "the pins must precede GEOSITE,cn");
        assert!(geosite < geoip, "GEOSITE,cn must precede GEOIP,CN");
        assert_eq!(rules.last().map(String::as_str), Some("MATCH,PROXY"));
    }

    /// v5.1: the two domestic resolvers are pinned `DIRECT` before the geo rules, so a mainland lookup cannot
    /// follow `MATCH,PROXY` when `GEOIP,CN` has no database to answer with.
    #[test]
    fn the_domestic_resolvers_are_pinned_direct_before_the_geo_rules() {
        let mut cfg = sample_cfg();
        cfg.rules.preset = RulesPreset::CnDirect;
        cfg.dns.direct_dns = vec!["223.5.5.5".to_string(), "119.29.29.29".to_string()];
        let rendered = render_with(&cfg, None);
        let rules = rule_lines(&rendered);
        let geosite = rules.iter().position(|rule| rule == "GEOSITE,cn,DIRECT").expect("geosite");
        for literal in ["223.5.5.5", "119.29.29.29"] {
            let pin = format!("IP-CIDR,{literal}/32,DIRECT,no-resolve");
            let at = rules
                .iter()
                .position(|rule| rule == &pin)
                .unwrap_or_else(|| panic!("{pin} is missing: {rules:?}"));
            assert!(at < geosite, "{pin} must precede GEOSITE,cn: {rules:?}");
        }
        // A file that lost a pin is refused: the query would leave through the proxy tail.
        let broken = rendered.yaml.replace("  - IP-CIDR,223.5.5.5/32,DIRECT,no-resolve\n", "");
        let violations = check(&broken);
        assert!(
            violations.iter().any(|v| v.contains("223.5.5.5") && v.contains("pinned DIRECT")),
            "{violations:?}"
        );
    }

    /// v5.1: an app the user pinned `DIRECT` keeps its QUIC. The reject still sits above the proxy pins, so a
    /// proxied QUIC flow still stalls into a TCP fallback instead of being carried as UDP.
    #[test]
    fn the_quic_reject_no_longer_precedes_a_users_direct_app() {
        let mut cfg = sample_cfg();
        cfg.rules.preset = RulesPreset::CnDirect;
        cfg.rules.custom = vec![json!({"type": "process", "value": "Doubao.exe", "action": "DIRECT"})];
        let rendered = render_with(&cfg, None);
        let rules = rule_lines(&rendered);
        let doubao =
            rules.iter().position(|rule| rule == "PROCESS-NAME,Doubao.exe,DIRECT").expect("doubao");
        let quic = rules.iter().position(|rule| rule == QUIC_REJECT).expect("quic reject");
        let pin = rules
            .iter()
            .position(|rule| rule == "DOMAIN-SUFFIX,google.com,PROXY")
            .expect("pinned google");
        assert!(doubao < quic, "the direct app must come before the QUIC reject: {rules:?}");
        assert!(quic < pin, "the QUIC reject must stay above the proxy pins: {rules:?}");
        assert!(check(&rendered.yaml).is_empty(), "{:?}", check(&rendered.yaml));
    }

    /// v5.1: a `::/0` route, a v6 gateway or a v6 fake-ip pool on an `ipv6: false` file is refused. That trio is
    /// what turned every AAAA answer into an eight-second blackhole on a host with no usable IPv6.
    #[test]
    fn an_ipv6_route_or_pool_is_refused_while_ipv6_is_off() {
        let cfg = sample_cfg();
        let clean = render_with(&cfg, None).yaml;
        assert!(check(&clean).is_empty(), "{:?}", check(&clean));
        assert!(!clean.contains("::/0"), "{clean}");
        assert!(!clean.contains("gateway-v6"), "{clean}");
        assert!(!clean.contains("fake-ip-range6"), "{clean}");

        for (needle, injection) in [
            ("tun route-address ::/0", "  route-address: [0.0.0.0/0, \"::/0\"]\n"),
            ("tun.gateway-v6", "  gateway-v6: \"fd99:1234::1/64\"\n"),
            ("dns.fake-ip-range6", "  fake-ip-range6: \"fd99:1234::1/64\"\n"),
        ] {
            let broken = clean.replace("tun:\n", &format!("tun:\n{injection}"));
            let violations = check(&broken);
            assert!(
                violations.iter().any(|v| v.contains("must not appear while ipv6 is off")),
                "{needle} was not refused: {violations:?}"
            );
        }
        // And the same trio is allowed once the user really asks for IPv6.
        let v6 = clean.replace("ipv6: false", "ipv6: true").replace(
            "tun:\n",
            "tun:\n  route-address: [0.0.0.0/0, \"::/0\"]\n  gateway-v6: \"fd99:1234::1/64\"\n",
        );
        assert!(
            !check(&v6).iter().any(|v| v.contains("must not appear while ipv6 is off")),
            "{:?}",
            check(&v6)
        );
    }

    /// A preset is a rule list, never a mihomo mode.    ///
    /// 2.0.1 patched `mode: global` for the global preset, and mihomo answers that by ignoring `rules:` and following its
    /// built-in `GLOBAL` group — whose default outbound is `DIRECT`. The button read global while every dial
    /// still left through the physical NIC. All three presets therefore render `mode: rule` and differ only
    /// in the rules below, which is what the next three tests pin down one preset at a time.
    fn preset_render(preset: RulesPreset) -> (String, Vec<String>) {
        let mut cfg = sample_cfg();
        cfg.rules.preset = preset;
        cfg.rules.direct_processes = vec!["xray.exe".to_string(), "mihomo.exe".to_string()];
        let rendered = render_with(&cfg, None);
        let rules = rule_lines(&rendered);
        (rendered.yaml, rules)
    }

    #[test]
    fn the_cn_direct_preset_sends_cn_domains_direct_and_everything_else_upstream() {
        let (yaml, rules) = preset_render(RulesPreset::CnDirect);
        assert!(yaml.starts_with("mode: rule\n"));
        assert!(rules.iter().any(|rule| rule == "GEOSITE,cn,DIRECT"), "{rules:?}");
        assert!(rules.iter().any(|rule| rule == "GEOIP,CN,DIRECT,no-resolve"), "{rules:?}");
        assert_eq!(rules.last().map(String::as_str), Some("MATCH,PROXY"));
        assert!(check(&yaml).is_empty(), "{:?}", check(&yaml));
    }

    /// global: the L1 guards stay (two TUNs would otherwise nest), the QUIC reject stays, and the two CN
    /// direct rules go away so nothing except L1 can bypass the upstream.
    #[test]
    fn the_global_preset_drops_the_cn_direct_rules_and_keeps_rule_mode() {
        let (yaml, rules) = preset_render(RulesPreset::Global);
        assert!(yaml.starts_with("mode: rule\n"), "global must not become mihomo's own global mode");
        assert!(!rules.iter().any(|rule| rule == "GEOSITE,cn,DIRECT"), "{rules:?}");
        assert!(!rules.iter().any(|rule| rule.starts_with("GEOIP,CN,")), "{rules:?}");
        // Layer 1 protects the core's own sockets: proxying mihomo's dial through mihomo is a loop.
        assert!(rules.iter().any(|rule| rule == "PROCESS-NAME,mihomo.exe,DIRECT"), "{rules:?}");
        assert!(rules.iter().any(|rule| rule == "PROCESS-NAME,xray.exe,DIRECT"), "{rules:?}");
        assert!(rules.iter().any(|rule| rule == "IP-CIDR,127.0.0.0/8,DIRECT,no-resolve"), "{rules:?}");
        // Layer 2 stays: a proxied QUIC flow stalls instead of falling back, so it is dropped.
        assert!(rules.iter().any(|rule| rule == QUIC_REJECT), "{rules:?}");
        assert_eq!(rules.last().map(String::as_str), Some("MATCH,PROXY"));
        assert!(check(&yaml).is_empty(), "{:?}", check(&yaml));
    }

    /// full direct: no outbound points at the proxy at all, and the fallback is `DIRECT` rather than `PROXY`.
    #[test]
    fn the_direct_preset_has_no_proxy_rule_and_ends_direct() {
        let (yaml, rules) = preset_render(RulesPreset::Direct);
        assert!(yaml.starts_with("mode: rule\n"));
        assert!(!rules.iter().any(|rule| rule.contains("PROXY")), "{rules:?}");
        assert!(
            !rules.iter().any(|rule| rule.starts_with("DOMAIN-SUFFIX,") && rule.ends_with(",PROXY")),
            "{rules:?}"
        );
        assert!(rules.iter().any(|rule| rule == "PROCESS-NAME,xray.exe,DIRECT"), "{rules:?}");
        assert_eq!(rules.last().map(String::as_str), Some("MATCH,DIRECT"));
        assert!(check(&yaml).is_empty(), "{:?}", check(&yaml));
    }

    #[test]
    fn the_controller_is_loopback_only_and_the_secret_never_sits_on_its_own() {
        let cfg = sample_cfg();
        let binding = binding();
        assert!(check(&render_with(&cfg, Some(&binding)).yaml).is_empty());

        // A rendered file whose controller listens everywhere is refused by the check.
        let bad = render_with(&cfg, Some(&binding))
            .yaml
            .replace("external-controller: 127.0.0.1:9090", "external-controller: 0.0.0.0:9090");
        let violations = check(&bad);
        assert!(violations.iter().any(|v| v.contains("0.0.0.0")), "{violations:?}");
        assert!(violations.iter().any(|v| v.contains("127.0.0.1")), "{violations:?}");

        // A secret with no endpoint is a file that cannot be used by any client.
        let orphan = "mode: rule\nsecret: \"abc\"\nfind-process-mode: strict\n";
        assert!(check(orphan).iter().any(|v| v.contains("without a controller endpoint")));
    }

    #[test]
    fn zero_bind_addresses_are_flagged_wherever_they_appear() {
        let violations = check("mode: rule\nbind-address: 0.0.0.0\nfind-process-mode: strict\n");
        assert!(violations.iter().any(|v| v.contains("0.0.0.0")), "{violations:?}");
    }

    #[test]
    fn the_poison_route_for_the_gateway_is_dropped_and_named() {
        let cfg = sample_cfg();
        let gateway: Ipv4Addr = "192.168.77.1".parse().expect("ip");
        let nodes = vec![
            "192.168.77.1/32".to_string(),  // the gateway itself: poison
            "192.168.77.50/32".to_string(), // a LAN host: already covered by 192.168.0.0/16
            "203.0.113.9/32".to_string(),  // a public node: legitimate
            "0.0.0.0/0".to_string(),       // everything: never
        ];
        let mut input = RenderInput::new(&cfg);
        input.gateway = Some(gateway);
        input.node_exclude_cidrs = &nodes;
        let rendered = render(&input);

        assert!(rendered.yaml.contains("- IP-CIDR,203.0.113.9/32,DIRECT,no-resolve"));
        assert!(!rendered.yaml.contains("192.168.77.1/32"), "the gateway must never be named as a single host");
        assert!(!rendered.yaml.contains("192.168.77.50/32"));
        assert!(!rendered.yaml.contains("0.0.0.0/0"));
        assert_eq!(rendered.dropped.len(), 3, "{:?}", rendered.dropped);
        assert!(rendered.dropped[0].contains("poison route"), "{:?}", rendered.dropped);
        assert!(check(&rendered.yaml).is_empty(), "{:?}", check(&rendered.yaml));
    }

    #[test]
    fn a_gateway_host_left_in_the_exclusion_list_is_caught_by_the_check() {
        let cfg = sample_cfg();
        let rendered = render_with(&cfg, None);
        let bad = rendered
            .yaml
            .replace("    - 192.168.0.0/16\n", "    - 192.168.0.0/16\n    - 192.168.77.1/32\n");
        let violations = check(&bad);
        assert!(violations.iter().any(|v| v.contains("single private host")), "{violations:?}");
        assert!(check(&bad).iter().any(|v| v.contains("poison route")), "{violations:?}");
    }

    #[test]
    fn find_process_mode_is_strict_even_when_the_config_asks_for_the_expensive_mode() {
        let mut cfg = sample_cfg();
        cfg.controller.find_process = true; // deliberately ignored, as in 1.1.7
        let yaml = render_with(&cfg, None).yaml;
        assert!(yaml.contains("find-process-mode: strict"));
        assert!(!yaml.contains("find-process-mode: always"));

        let bad = yaml.replace("find-process-mode: strict", "find-process-mode: always");
        assert!(check(&bad).iter().any(|v| v.contains("must never be `always`")));
    }

    #[test]
    fn an_unusable_adapter_name_falls_back_to_auto_detect_instead_of_breaking_the_file() {
        let cfg = sample_cfg();
        for hostile in ["Ether \"net\"", "line\nbreak", "  ", "tab\there"] {
            let mut input = RenderInput::new(&cfg);
            input.outbound_interface = hostile;
            let rendered = render(&input);
            assert!(rendered.pinned.is_none(), "{hostile:?} must not be pinned");
            assert!(rendered.yaml.contains(UNPINNED_COMMENT), "{hostile:?}");
            assert!(check(&rendered.yaml).is_empty(), "{hostile:?}: {:?}", check(&rendered.yaml));
        }

        let mut input = RenderInput::new(&cfg);
        input.outbound_interface = "Ethernet";
        let rendered = render(&input);
        assert_eq!(rendered.pinned.as_deref(), Some("Ethernet"));
        assert!(rendered.yaml.contains("interface-name: \"Ethernet\""));
        assert!(!rendered.yaml.contains(UNPINNED_COMMENT));
    }

    #[test]
    fn the_direct_preset_stops_at_match_and_renders_no_china_rules() {
        let mut cfg = sample_cfg();
        cfg.rules.preset = RulesPreset::Direct;
        let rules = rule_lines(&render_with(&cfg, None));
        assert_eq!(rules.last().map(String::as_str), Some("MATCH,DIRECT"));
        assert!(!rules.iter().any(|rule| rule.starts_with("GEOSITE")), "{rules:?}");
        assert!(!rules.iter().any(|rule| rule.contains("google.com")), "{rules:?}");
        assert!(rules.iter().any(|rule| rule == QUIC_REJECT), "layer 2 stays in every preset");
    }

    #[test]
    fn the_global_preset_keeps_the_pins_but_drops_the_china_geo_rules() {
        let mut cfg = sample_cfg();
        cfg.rules.preset = RulesPreset::Global;
        let rules = rule_lines(&render_with(&cfg, None));
        assert!(rules.iter().any(|rule| rule == "DOMAIN-SUFFIX,gemini.google.com,PROXY") || rules.iter().any(|rule| rule == "DOMAIN-SUFFIX,google.com,PROXY"));
        assert!(!rules.iter().any(|rule| rule.starts_with("GEOSITE")), "{rules:?}");
        assert_eq!(rules.last().map(String::as_str), Some("MATCH,PROXY"));
    }

    #[test]
    fn the_browser_only_preset_proxies_the_named_processes_only() {
        let mut cfg = sample_cfg();
        cfg.rules.preset = RulesPreset::BrowserOnly;
        cfg.rules.proxy_processes = vec!["chrome.exe".to_string(), "bad name".to_string()];
        let rendered = render_with(&cfg, None);
        let rules = rule_lines(&rendered);
        assert!(rules.iter().any(|rule| rule == "PROCESS-NAME,chrome.exe,PROXY"), "{rules:?}");
        assert!(!rendered.yaml.contains("PROCESS-NAME,bad name"), "an unusable name must not be written");
        assert!(rendered.warnings.iter().any(|warning| warning.contains("bad name")), "{:?}", rendered.warnings);
        assert_eq!(rules.last().map(String::as_str), Some("MATCH,DIRECT"));
    }

    #[test]
    fn a_legacy_custom_rule_becomes_a_comment_and_a_warning_not_a_silent_drop() {
        let mut cfg = sample_cfg();
        cfg.rules.custom = vec![
            json!({"type": "domain-suffix", "value": "github.com", "action": "PROXY"}),
            json!({"type": "DomainKeyword", "value": "ads", "action": "REJECT"}),
        ];
        let rendered = render_with(&cfg, None);
        assert!(rendered.yaml.contains("  - DOMAIN-SUFFIX,github.com,PROXY"));
        assert!(rendered.yaml.contains("# not rendered (the 1.1.7 renderer does not support domainkeyword): ads"));
        assert_eq!(rendered.warnings.len(), 1, "{:?}", rendered.warnings);
        assert!(check(&rendered.yaml).is_empty(), "{:?}", check(&rendered.yaml));
    }

    #[test]
    fn traffic_rules_render_as_and_clauses_and_profiles_are_refused_out_loud() {
        let mut cfg = sample_cfg();
        cfg.rules.traffic_rules = vec![
            json!({"enabled": true, "name": "chrome->corp", "process": "chrome.exe", "target_type": "domain-suffix", "target": "corp.example.com", "action": "direct"}),
            json!({"enabled": true, "name": "port rule", "ports": "80;443", "target_type": "ip-cidr", "target": "198.51.100.0/24", "action": "block"}),
            json!({"enabled": true, "name": "profile rule", "target_type": "domain", "target": "a.example.com", "action": "profile", "profile_id": "work"}),
            json!({"enabled": false, "name": "off", "target_type": "domain", "target": "b.example.com", "action": "proxy"}),
        ];
        let rendered = render_with(&cfg, None);
        assert!(rendered.yaml.contains("  - AND,((PROCESS-NAME,chrome.exe),(DOMAIN-SUFFIX,corp.example.com)),DIRECT"));
        assert!(rendered.yaml.contains("  - AND,((IP-CIDR,198.51.100.0/24,no-resolve),(DST-PORT,80,443)),REJECT"));
        assert!(!rendered.yaml.contains("b.example.com"), "a disabled rule is not rendered");
        assert!(
            rendered.warnings.iter().any(|warning| warning.contains("profile rule")),
            "{:?}",
            rendered.warnings
        );
        assert!(check(&rendered.yaml).is_empty(), "{:?}", check(&rendered.yaml));
    }

    #[test]
    fn fallbacks_turn_the_group_into_a_fallback_and_socks_gets_udp() {
        let mut cfg = sample_cfg();
        cfg.upstream.fallbacks = vec![FallbackUpstream {
            kind: Some(UpstreamKind::Http),
            host: "127.0.0.1".to_string(),
            port: 7890,
            ..Default::default()
        }];
        let rendered = render_with(&cfg, None);
        assert!(rendered.yaml.contains("    type: fallback"));
        assert!(rendered.yaml.contains("      - \"Upstream-2\""));
        assert!(rendered.yaml.contains("    url: \"https://www.gstatic.com/generate_204\""));
        assert!(rendered.yaml.contains("  - name: \"Upstream-2\"\n    type: http"));
        // socks5 carries udp, http must not (mihomo rejects the key for http)
        let upstream_block = rendered.yaml.split("  - name: \"Upstream\"\n").nth(1).expect("upstream").to_string();
        assert!(upstream_block.starts_with("    type: socks5\n    server: \"127.0.0.1\"\n    port: 11808\n    udp: true"));
        assert!(!rendered.yaml.contains("  - name: \"Upstream-2\"\n    type: http\n    server: \"127.0.0.1\"\n    port: 7890\n    udp"));
    }

    #[test]
    fn the_masked_copy_keeps_the_shape_and_hides_the_secret() {
        let cfg = sample_cfg();
        let binding = binding();
        let rendered = render_with(&cfg, Some(&binding));
        let masked = rendered.masked();
        assert!(!masked.contains("0123456789abcdef0123456789abcdef"));
        assert!(masked.contains(&format!("secret: \"{SECRET_MASK}\"")));
        assert_eq!(masked.lines().count(), rendered.path_lines());
        // the debug shape never carries the yaml either
        let debug = format!("{rendered:?}");
        assert!(!debug.contains("0123456789abcdef"), "{debug}");
    }

    #[test]
    fn write_refuses_a_file_that_fails_the_check() {
        let dir = std::env::temp_dir().join(format!("le-render-write-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("temp dir");
        let path = dir.join("config.generated.yaml");

        let broken = Rendered {
            yaml: "mode: rule\nexternal-controller: 0.0.0.0:9090\n".to_string(),
            pinned: None,
            dropped: Vec::new(),
            warnings: Vec::new(),
        };
        let err = write(&path, &broken).expect_err("must refuse");
        assert!(matches!(err, RenderError::Invariant { .. }), "{err}");
        assert!(!path.exists(), "a refused file must not be created");

        let good = render_with(&sample_cfg(), None);
        write(&path, &good).expect("valid file is written");
        let written = std::fs::read_to_string(&path).expect("read back");
        assert_eq!(written, good.yaml);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_custom_rule_never_runs_into_the_next_line() {
        // `CustomRule::yaml_line` carries no newline. Appending it verbatim produced
        // `...PROXY  - MATCH,PROXY` — one rule, silently swallowed, and `mihomo -t` would not notice.
        // 2.1.0 moved custom rules above L3, so the neighbour is the pinned suffix, not `MATCH`.
        let mut cfg = sample_cfg();
        cfg.rules.custom = vec![json!({"type": "domain-suffix", "value": "a.example.com", "action": "PROXY"})];
        let yaml = render_with(&cfg, None).yaml;
        // v5.1: the neighbour of the last user rule is the QUIC reject now, not the first proxy pin.
        assert!(yaml.contains("  - DOMAIN-SUFFIX,a.example.com,PROXY\n  - AND,((NETWORK,UDP)"), "{yaml}");
        assert!(!yaml.contains("PROXY  - "), "two rules on one line");

        cfg.rules.custom = vec![json!({"type": "ip-cidr", "value": "198.51.100.0/24", "action": "DIRECT"})];
        let yaml = render_with(&cfg, None).yaml;
        assert!(yaml.contains("  - IP-CIDR,198.51.100.0/24,DIRECT,no-resolve\n"), "{yaml}");
        assert!(yaml.ends_with("  - MATCH,PROXY\n"), "{yaml}");
        assert!(!yaml.contains("no-resolve  - "), "two rules on one line");
    }

    #[test]
    fn an_empty_nameserver_list_is_replaced_and_never_emitted() {
        // Found by running the real `mihomo -t` against a lab config whose dns block was empty:
        // "if DNS configuration is turned on, NameServer cannot be empty".
        let mut cfg = sample_cfg();
        cfg.dns.direct_dns.clear();
        let rendered = render_with(&cfg, None);
        // v5.1: the main list is DoH; the installer defaults are the foreign block's bootstrap and the
        // domestic policy's resolvers, not the main nameserver any more.
        assert!(rendered.yaml.contains("  default-nameserver:\n    - \"223.5.5.5\"\n    - \"119.29.29.29\"\n"), "{}", rendered.yaml);
        assert!(
            rendered.yaml.contains(&format!(
                "  nameserver-policy:\n    \"{DOMESTIC_POLICY_KEY}\":\n      - \"223.5.5.5\"\n      - \"119.29.29.29\"\n"
            )),
            "{}",
            rendered.yaml
        );
        assert!(rendered.warnings.iter().any(|w| w.contains("direct_dns is empty")), "{:?}", rendered.warnings);
        assert!(check(&rendered.yaml).is_empty(), "{:?}", check(&rendered.yaml));

        // And the invariant catches an empty list regardless of how it got there.
        let broken = rendered
            .yaml
            .replace("    - \"https://1.1.1.1/dns-query#PROXY\"\n", "")
            .replace("    - \"https://8.8.8.8/dns-query#PROXY\"\n", "");
        assert!(check(&broken).iter().any(|v| v.contains("nameserver must list")), "{:?}", check(&broken));

        // A configured list is used as written for the domestic block, with no warning.
        cfg.dns.direct_dns = vec!["1.1.1.1".to_string()];
        let rendered = render_with(&cfg, None);
        assert!(rendered.yaml.contains("      - \"1.1.1.1\"\n"));
        assert!(!rendered.warnings.iter().any(|w| w.contains("direct_dns")));
    }

    /// v6.1.5: generic Tailscale coexistence bypass. On the default clash-rs core the fork's fake-IP
    /// pool lives at 100.99.0.0/16 inside CGNAT, so the bypass must split around it; on mihomo the pool is
    /// 198.18.0.0/16, so the whole /10 is safe. The split must stay canonical and exact, or either Tailscale
    /// peers or the fake-IP pool loses its route.
    #[test]
    fn tailscale_bypass_splits_around_the_active_fake_ip_pool() {
        let cfg = sample_cfg();
        let rendered = render_with(&cfg, None);
        let yaml = &rendered.yaml;
        assert!(check(yaml).is_empty(), "{:?}", check(yaml));
        assert_eq!(yaml.matches("    - \"+.ts.net\"\n").count(), 1, "{yaml}");
        assert!(
            yaml.contains(&format!("    \"{TAILSCALE_POLICY_DOMAIN}\":\n      - \"{TAILSCALE_MAGIC_DNS}\"\n")),
            "{yaml}"
        );
        let rules = rule_lines(&rendered);
        assert_eq!(rules.first().map(String::as_str), Some("DOMAIN-SUFFIX,ts.net,DIRECT"), "{rules:?}");

        let expected = [
            "100.64.0.0/11",
            "100.96.0.0/15",
            "100.98.0.0/16",
            "100.100.0.0/14",
            "100.104.0.0/13",
            "100.112.0.0/12",
        ];
        let excluded = route_excludes(&rendered);
        for cidr in expected {
            assert!(excluded.iter().any(|entry| entry == cidr), "{cidr} missing from {excluded:?}");
            assert!(
                rules.iter().any(|rule| rule == &format!("IP-CIDR,{cidr},DIRECT,no-resolve")),
                "{cidr} missing from rules: {rules:?}"
            );
        }
        assert!(!excluded.iter().any(|entry| entry == TAILSCALE_CGNAT_CIDR), "{excluded:?}");
        assert!(!rules.iter().any(|rule| rule == "IP-CIDR,100.64.0.0/10,DIRECT,no-resolve"), "{rules:?}");

        let covers = |entries: &[String], ip: Ipv4Addr| {
            let ip = u32::from(ip) as u64;
            entries.iter().any(|entry| {
                let (base, bits) = parse_ipv4_cidr(entry).expect("valid CIDR");
                let (start, end) = cidr_range(base, bits);
                (start..=end).contains(&ip)
            })
        };
        let direct_cidrs: Vec<String> = rules
            .iter()
            .filter_map(|rule| rule.strip_prefix("IP-CIDR,").and_then(|rest| rest.strip_suffix(",DIRECT,no-resolve")))
            .map(str::to_string)
            .collect();
        for ip in ["100.64.0.1", "100.98.255.254", "100.100.100.100", "100.127.255.254"] {
            let ip: Ipv4Addr = ip.parse().expect("ip");
            assert!(covers(&excluded, ip), "{ip} must be excluded from TUN");
            assert!(covers(&direct_cidrs, ip), "{ip} must be pinned DIRECT");
        }
        // The local fake-IP pool remains inside the tunnel; only the tailnet range around it is bypassed.
        let fake_ip: Ipv4Addr = "100.99.0.5".parse().expect("ip");
        assert!(!covers(&excluded, fake_ip), "{excluded:?}");
        assert!(!covers(&direct_cidrs, fake_ip), "{direct_cidrs:?}");

        // Mihomo uses 198.18.0.0/16, outside CGNAT: no split is needed and the whole /10 is bypassed.
        let mut mihomo = sample_cfg();
        mihomo.core = CoreKind::Mihomo;
        let rendered = render_with(&mihomo, None);
        assert!(check(&rendered.yaml).is_empty(), "{:?}", check(&rendered.yaml));
        assert!(route_excludes(&rendered).iter().any(|entry| entry == "100.64.0.0/10"), "{}", rendered.yaml);
        assert!(
            rule_lines(&rendered).iter().any(|rule| rule == "IP-CIDR,100.64.0.0/10,DIRECT,no-resolve"),
            "{}",
            rendered.yaml
        );

        // A mihomo user pool that overlaps CGNAT gets the same subtraction (generic, not a fixed /16).
        mihomo.dns.fake_ip_range = "100.96.0.1/16".to_string();
        let rendered = render_with(&mihomo, None);
        assert!(check(&rendered.yaml).is_empty(), "{:?}", check(&rendered.yaml));
        let excluded = route_excludes(&rendered);
        assert!(!excluded.iter().any(|entry| entry == "100.64.0.0/10"), "{excluded:?}");
        let fake_ip: Ipv4Addr = "100.96.0.5".parse().expect("ip");
        let fake = u64::from(u32::from(fake_ip));
        assert!(
            !excluded.iter().any(|entry| {
                let (base, bits) = parse_ipv4_cidr(entry).expect("cidr");
                let (start, end) = cidr_range(base, bits);
                (start..=end).contains(&fake)
            }),
            "{excluded:?}"
        );
    }

    /// The one plaintext policy exception outside the domestic block is the exact MagicDNS key. A different
    /// key or a different plaintext resolver under that key is still refused.
    #[test]
    fn the_tailscale_policy_exception_is_exactly_magic_dns() {
        let rendered = render_with(&sample_cfg(), None);
        let clean = &rendered.yaml;
        assert!(check(clean).is_empty(), "{:?}", check(clean));
        let wrong_key = clean.replace("\"+.ts.net\":", "\"+.example.com\":");
        assert!(
            check(&wrong_key).iter().any(|v| v.contains("plaintext outside the domestic block")),
            "{:?}",
            check(&wrong_key)
        );
        let wrong_dns = clean.replace("      - \"100.100.100.100\"\n", "      - \"223.5.5.5\"\n");
        assert!(
            check(&wrong_dns).iter().any(|v| v.contains("must be 100.100.100.100")),
            "{:?}",
            check(&wrong_dns)
        );
    }

    /// v5.1: the whole point of the DNS change is that a plaintext resolver cannot come back as the main one,
    /// and that a plaintext entry cannot appear outside the domestic block.
    #[test]
    fn the_dns_block_is_doh_bound_with_a_bootstrap_and_one_domestic_exception() {
        let cfg = sample_cfg();
        let rendered = render_with(&cfg, None);
        let yaml = &rendered.yaml;
        assert!(yaml.contains("  respect-rules: true\n"), "{yaml}");
        assert!(
            yaml.contains("  nameserver:\n    - \"https://1.1.1.1/dns-query#PROXY\"\n    - \"https://8.8.8.8/dns-query#PROXY\"\n"),
            "{yaml}"
        );
        assert!(check(yaml).is_empty(), "{:?}", check(yaml));

        // A plaintext main resolver is refused outright.
        let plain = yaml.replace(
            "    - \"https://1.1.1.1/dns-query#PROXY\"\n    - \"https://8.8.8.8/dns-query#PROXY\"\n",
            "    - \"223.5.5.5\"\n",
        );
        assert!(check(&plain).iter().any(|v| v.contains("is plaintext")), "{:?}", check(&plain));

        // So is a DoH entry that forgot the outbound.
        let unbound = yaml.replace("https://1.1.1.1/dns-query#PROXY", "https://1.1.1.1/dns-query");
        assert!(check(&unbound).iter().any(|v| v.contains("must name its outbound")), "{:?}", check(&unbound));

        // And a plaintext resolver smuggled under a non-domestic policy key.
        let smuggled = yaml.replace(
            &format!("    \"{DOMESTIC_POLICY_KEY}\":\n"),
            "    \"+.example.com\":\n",
        );
        assert!(check(&smuggled).iter().any(|v| v.contains("plaintext outside the domestic block")), "{:?}", check(&smuggled));

        // respect-rules is not optional either.
        let no_rules = yaml.replace("  respect-rules: true\n", "");
        assert!(check(&no_rules).iter().any(|v| v.contains("respect-rules: true is required")), "{:?}", check(&no_rules));
    }

    #[test]
    fn a_written_config_is_not_readable_by_every_account() {
        // The file carries the controller secret in clear text. Writing it and leaving the inherited
        // `Users: read` in place would hand the controller to every interactive account on the machine.
        let cfg = sample_cfg();
        let rendered = render_with(&cfg, None);
        let dir = std::env::temp_dir().join(format!("le-render-acl-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("temp dir");
        let path = dir.join("config.generated.yaml");

        write(&path, &rendered).expect("the write succeeds and the DACL is narrowed");

        let out = std::process::Command::new("icacls")
            .arg(&path)
            .output()
            .expect("icacls runs on every supported Windows");
        let text = String::from_utf8_lossy(&out.stdout).to_lowercase();
        assert!(text.contains("system:"), "{text}");
        assert!(text.contains("administrators:"), "{text}");
        assert!(!text.contains("(i)"), "inherited entries are gone: {text}");
        for unwanted in ["everyone", "users:", "authenticated users"] {
            assert!(!text.contains(unwanted), "{unwanted} must not keep access: {text}");
        }
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn render_checked_passes_on_the_default_config_and_counts_unsupported_rules() {
        let mut cfg = sample_cfg();
        cfg.rules.custom = vec![
            json!({"type": "domain", "value": "a.example.com", "action": "DIRECT"}),
            json!({"type": "domain-keyword", "value": "ads", "action": "REJECT"}),
        ];
        assert!(render_checked(&RenderInput::new(&cfg)).is_ok());
        assert_eq!(rendered_custom_rules(&cfg), (1, 1));
    }

    #[test]
    fn normalize_agent_domain_strips_prefixes_scheme_port_and_rejects_garbage() {
        assert_eq!(normalize_agent_domain("claude.ai").as_deref(), Some("+.claude.ai"));
        assert_eq!(normalize_agent_domain("*.anthropic.com").as_deref(), Some("+.anthropic.com"));
        assert_eq!(normalize_agent_domain("+.openai.com").as_deref(), Some("+.openai.com"));
        assert_eq!(
            normalize_agent_domain("https://chatgpt.com:443/path").as_deref(),
            Some("+.chatgpt.com")
        );
        assert_eq!(normalize_agent_domain("  *.Anthropic.COM ").as_deref(), Some("+.anthropic.com"));
        assert!(normalize_agent_domain("").is_none());
        assert!(normalize_agent_domain("not-a-domain").is_none());
        assert!(normalize_agent_domain("example .com").is_none());
    }

    #[test]
    fn compat_off_keeps_the_default_dns_block_without_a_policy() {
        let mut cfg = sample_cfg();
        // H4: compat now defaults on, so the off-case must state the operator's explicit choice.
        cfg.dns.agent_compat.enabled = false;
        let rendered = render_with(&cfg, None);
        // v5.1: the policy block itself is no longer optional — it carries the domestic-direct exception that
        // keeps `+.cn` off the DoH path. What compat adds on top is the per-domain DoH + fake-ip-filter entry.
        assert!(rendered.yaml.contains("nameserver-policy:"));
        assert!(rendered.yaml.contains(DOMESTIC_POLICY_KEY));
        assert!(!rendered.yaml.contains(&format!("    \"+.claude.ai\":")));
        assert!(!rendered.yaml.contains("+.claude.ai"));
        assert!(check(&rendered.yaml).is_empty(), "{:?}", check(&rendered.yaml));
        // The default (absent choice) is on and renders all 17 built-ins.
        let on = render_with(&sample_cfg(), None);
        assert!(on.yaml.contains("nameserver-policy:"));
        assert!(on.yaml.contains("+.claude.ai"));
    }

    #[test]
    fn compat_on_filters_the_domains_and_resolves_them_via_proxy_bound_doh() {
        let mut cfg = sample_cfg();
        cfg.dns.agent_compat.enabled = true;
        let rendered = render_with(&cfg, None);
        let yaml = &rendered.yaml;

        for domain in crate::config::BUILTIN_AGENT_COMPAT_DOMAINS {
            assert!(yaml.contains(&format!("    - \"{domain}\"")), "filter missing {domain}");
            assert!(yaml.contains(&format!("    \"{domain}\":")), "policy missing {domain}");
        }
        assert!(yaml.contains("  fake-ip-filter-mode: blacklist\n"));
        assert!(yaml.contains("https://1.1.1.1/dns-query#PROXY"));
        assert!(yaml.contains("https://8.8.8.8/dns-query#PROXY"));
        assert!(check(yaml).is_empty(), "{:?}", check(yaml));
    }

    #[test]
    fn old_stored_short_list_keeps_the_builtin_set_and_appends_custom() {
        let mut cfg = sample_cfg();
        cfg.dns.agent_compat.enabled = true;
        // Legacy installs stored the old four as the whole list; that must not drop the newer built-ins.
        cfg.dns.agent_compat.domains = vec![
            "+.claude.ai".to_string(),
            "https://custom.example.com/path".to_string(),
        ];
        let effective = cfg.dns.agent_compat.effective_domains();
        assert!(effective.contains(&"+.x.ai"));
        assert!(effective.contains(&"+.poe.com"));
        assert!(effective.contains(&"https://custom.example.com/path"));

        let rendered = render_with(&cfg, None);
        let yaml = &rendered.yaml;
        assert!(yaml.contains("    - \"+.custom.example.com\""));
        assert!(yaml.contains("    - \"+.x.ai\""));
        assert!(check(yaml).is_empty(), "{:?}", check(yaml));
    }

    #[test]
    fn compat_on_with_custom_domains_normalises_and_deduplicates() {
        let mut cfg = sample_cfg();
        cfg.dns.agent_compat.enabled = true;
        cfg.dns.agent_compat.domains = vec![
            "*.claude.ai".to_string(),
            "claude.ai".to_string(),
            "https://perplexity.ai:8443".to_string(),
        ];
        let rendered = render_with(&cfg, None);
        let yaml = &rendered.yaml;
        assert!(yaml.contains("    - \"+.claude.ai\""));
        assert!(yaml.contains("    - \"+.perplexity.ai\""));
        // claude.ai and *.claude.ai collapse to one entry.
        assert_eq!(yaml.matches("+.claude.ai").count(), 2, "one filter entry + one policy entry");
        assert!(check(yaml).is_empty(), "{:?}", check(yaml));
    }
}
