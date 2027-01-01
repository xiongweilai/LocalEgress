//! Config translation layer: LocalEgress (mihomo) YAML → forked LocalEgress-Engine YAML.
//!
//! The translation starts from [`crate::render::render`] output — it never re-invents the user's rules,
//! exclusions, DNS policy or controller binding. Only the fields clash-rs cannot accept are rewritten,
//! and **every** rewrite or omission produces an explicit warning. Nothing is silently dropped.
//!
//! Field status was established empirically against the shipped `clash-rs.exe v0.14.1`
//! (`-t --strict-config`, raw controller probe, and upstream `config/def.rs`), and is documented
//! field-by-field in `docs/clash-rs-配置平移对照表.md`.
//!
//! * direct: `mode`, `ipv6`, `log-level`, `interface-name` (physical egress), `external-controller`,
//!   `secret`, `dns.{enable,ipv6,enhanced-mode,fake-ip-range,use-hosts,respect-rules,fake-ip-filter,nameserver,nameserver-policy}`,
//!   `tun.{enable,stack,mtu,dns-hijack,auto-route,auto-detect-interface,strict-route,route-exclude-address}`,
//!   `proxies` (socks5), `proxy-groups` (select/fallback), `rules` (PROCESS-NAME, IP-CIDR, AND,
//!   DOMAIN-SUFFIX, GEOSITE, GEOIP, MATCH).
//! * translated: `tun.interface-name` (`Meta`) → `tun.device-id` (`LocalEgress-TUN`, F3);
//!   `ipv6: true` additionally emits `tun.gateway-v6: "fd99:1234::1/64"` aligned with the
//!   fork's IPv6 fake-ip pool (F3); `dns.fake-ip-range` moves off `198.18.0.1/16` to
//!   `100.99.0.1/16`, and `dns.fake-ip-range6: "fd99:1234::1/64"` is added **only** while the
//!   app-level IPv6 is on (v5.1: a v6 pool and a `::/0` route on a host with no usable IPv6 is
//!   a blackhole — see [`FORK_ROUTE_ADDRESS_V4`]).
//! * unsupported (kept as explicit warnings, F4): `find-process-mode`,
//!   `dns.fake-ip-filter-mode`, `proxies[].type: http`.
//! * fixed in the fork core (F1/F2): `/configs -> tun.enable`, `/traffic`, `/logs`.

/// The fork core's fake-IP pools (F3), in the same `addr/len` form the core config uses.
///
/// These describe **only** the `clash-rs`/`LocalEgress-Engine` core. They are deliberately not
/// referenced by `audit::is_fake_ip`: `100.99.0.0/16` lives inside `100.64.0.0/10` (CGNAT), so
/// treating it as a generic fake-IP range would misjudge a real carrier-grade NAT address on the
/// mihomo core. P7 obtains them through `audit::fake_ip_pool(CoreKind::ClashRs, ..)` only.
pub const FORK_FAKE_IP_RANGE: &str = "100.99.0.1/16";
pub const FORK_FAKE_IP_RANGE6: &str = "fd99:1234::1/64";
pub const FORK_TUN_GATEWAY_V6: &str = "fd99:1234::1/64";

/// The adapter name the fork core creates for its TUN (`tun.device-id`).
///
/// The fork translation writes this unconditionally: the app-level `tun.adapter_name` stays `Meta`
/// for mihomo's rendered config, but `LocalEgress-Engine` never binds an adapter called `Meta`.
pub const FORK_TUN_DEVICE_ID: &str = "LocalEgress-TUN";

/// G2: the TUN route set the fork starts with. `route-address ::/0` is what makes the fork's
/// Windows route/WFP layer carry IPv6, and the IPv4 default is kept beside it so adding the v6
/// prefix never quietly drops the IPv4 takeover. Both are declarative TUN routes, not system
/// `route add` entries; the poison-route rule in `check()` exempts this one line.
pub const FORK_ROUTE_ADDRESS: &str = "[0.0.0.0/0, \"::/0\"]";

/// v5.1: the same route set **without** the IPv6 default. This is what an `ipv6: false` config gets.
///
/// The unconditional `::/0` of the first cut is the "google fine, baidu dead" bug: on a host with no usable
/// IPv6 the tunnel swallowed every AAAA answer, the core dialled `[2409:…]:443`, and the interface bind failed
/// `os error 10022` — 1488 times in one 11-minute window, eight seconds per domestic site.
pub const FORK_ROUTE_ADDRESS_V4: &str = "[0.0.0.0/0]";

/// Translation outcome. `warnings` is the complete list of things that changed or could not be
/// expressed; the caller logs each line and puts it in the delivery report.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Translated {
    pub yaml: String,
    pub warnings: Vec<String>,
}

/// Translate a rendered LocalEgress config for clash-rs 0.14.1.
///
/// Pure: no file, no process, no machine state. The caller decides whether to write or start anything.
pub fn translate(mihomo_yaml: &str) -> Translated {
    let lines: Vec<&str> = mihomo_yaml.lines().map(|line| line.trim_end_matches('\r')).collect();
    let mut warnings: Vec<String> = Vec::new();
    let dropped_proxies = unsupported_http_proxies(&lines, &mut warnings);

    let mut out: Vec<String> = Vec::new();
    let mut section = String::new();
    let mut in_tun = false;
    // v5.1: read up front, so the `dns` and `tun` rewrites below never depend on section order in the input.
    let ipv6_enabled = lines.iter().any(|line| line.trim() == "ipv6: true");
    let mut tun_device_id_present = false;
    let mut skip_proxy_block = false;

    for line in &lines {
        let trimmed = line.trim();

        // Section tracking: top-level keys end with ':' and start at column 0.
        if !line.starts_with([' ', '\t', '#']) {
            if let Some(name) = trimmed.strip_suffix(':') {
                section = name.to_string();
                in_tun = section == "tun";
                skip_proxy_block = false;
            } else {
                in_tun = false;
                skip_proxy_block = false;
            }
        }

        if section == "proxies" {
            if let Some(name) = trimmed.strip_prefix("- name:") {
                let name = name.trim().trim_matches('"');
                skip_proxy_block = dropped_proxies.iter().any(|dropped| dropped == name);
            }
            if skip_proxy_block {
                continue;
            }
        }

        // Unsupported top-level field.
        if trimmed.starts_with("find-process-mode:") {
            warnings.push(
                "unsupported field find-process-mode: clash-rs 0.14.1 has no process-finder \
                 setting; PROCESS-NAME rules are kept in the file but runtime process attribution \
                 is unverified"
                    .to_string(),
            );
            continue;
        }

        if in_tun {
            if let Some(rest) = trimmed.strip_prefix("interface-name:") {
                let value = rest.trim();
                // F3: never expose the `Meta` / upstream adapter name to the OS.
                let fork_device_id = format!("\"{FORK_TUN_DEVICE_ID}\"");
                out.push(format!("  device-id: {fork_device_id}"));
                tun_device_id_present = true;
                warnings.push(format!(
                    "translated tun.interface-name {value} → tun.device-id {fork_device_id} \
                     (F3: fork default adapter name, never Meta/utun1989)"
                ));
                continue;
            }
            if trimmed.starts_with("stack: gvisor") {
                warnings.push(
                    "semantic difference tun.stack=gvisor: the fork core accepts the key but \
                     routes all four stack names through its native smoltcp stack, not mihomo's gVisor"
                        .to_string(),
                );
            }
        }

        if section == "dns" && trimmed.starts_with("fake-ip-range:") {
            out.push(format!("  fake-ip-range: {}", FORK_FAKE_IP_RANGE));
            warnings.push(
                "F3: translated dns.fake-ip-range 198.18.0.1/16 → 100.99.0.1/16 \
                 (no upstream 198.18 fingerprint; add dns.fake-ip-range6 fd99:1234::1/64)"
                    .to_string(),
            );
            continue;
        }

        if section == "dns" && trimmed.starts_with("fake-ip-range6:") {
            if ipv6_enabled {
                out.push(format!("  fake-ip-range6: \"{}\"", FORK_FAKE_IP_RANGE6));
                warnings.push(
                    "F3: translated dns.fake-ip-range6 → fd99:1234::1/64 (ULA, aligned with tun.gateway-v6)"
                        .to_string(),
                );
            } else {
                warnings.push(
                    "dropped dns.fake-ip-range6: the app-level ipv6 is off, and a v6 fake-ip pool with no \
                     usable local IPv6 turns every AAAA answer into a blackhole (v5.1 B4)"
                        .to_string(),
                );
            }
            continue;
        }

        if section == "dns" && trimmed.starts_with("fake-ip-filter-mode:") {
            warnings.push(
                "unsupported field dns.fake-ip-filter-mode: clash-rs 0.14.1 has no such key; \
                 fake-ip-filter is applied as a blacklist by design"
                    .to_string(),
            );
            continue;
        }

        // Drop group entries referencing a removed proxy rather than leaving a dangling name that
        // would make clash-rs refuse the whole config.
        if section == "proxy-groups" {
            let mut dropped_ref = false;
            for name in &dropped_proxies {
                if trimmed.contains(&format!("\"{name}\"")) {
                    dropped_ref = true;
                    warnings.push(format!(
                        "removed group reference to unsupported http proxy {name}"
                    ));
                }
            }
            if dropped_ref {
                continue;
            }
        }

        out.push(line.to_string());
    }

    // G2 (v5.1): the fork TUN carries IPv6 **only** when the app asks for it. The first cut wrote
    // `gateway-v6` + `route-address ::/0` + `fake-ip-range6` unconditionally, and on a host whose physical NIC
    // had no IPv6 that combination was a blackhole: AAAA answers entered the tunnel, the core dialled
    // `[2409:…]:443`, the interface bind failed `os error 10022`, and the app waited out its eight-second
    // timeout — inside China everything died while the proxied sites stayed fine (v5.1 B4 root-cause receipt).
    let route_address = if ipv6_enabled { FORK_ROUTE_ADDRESS } else { FORK_ROUTE_ADDRESS_V4 };
    let tun_at = out.iter().rposition(|line| line.trim() == "tun:").unwrap_or(0);
    if ipv6_enabled && !out.iter().any(|line| line.trim().starts_with("gateway-v6:")) {
        out.insert(tun_at + 1, format!("  gateway-v6: \"{}\"", FORK_TUN_GATEWAY_V6));
        warnings.push(format!(
            "G2: added tun.gateway-v6: {FORK_TUN_GATEWAY_V6} (fork TUN IPv6 gateway, aligned with \
             dns.fake-ip-range6; app-level ipv6=true is why it is here)"
        ));
    }
    if !out.iter().any(|line| line.trim().starts_with("route-address:")) {
        let at = out.iter().rposition(|line| line.trim() == "tun:").unwrap_or(0);
        out.insert(at + 1, format!("  route-address: {route_address}"));
        warnings.push(if ipv6_enabled {
            format!(
                "G2: added tun.route-address: {route_address} (::/0 carries IPv6 into the TUN; \
                 0.0.0.0/0 keeps the IPv4 takeover)"
            )
        } else {
            format!(
                "G2: added tun.route-address: {route_address} (IPv4 only — app-level ipv6 is false, so no v6 \
                 prefix enters the tunnel)"
            )
        });
    }

    if ipv6_enabled && !out.iter().any(|line| line.trim().starts_with("fake-ip-range6:")) {
        if let Some(at) = out.iter().rposition(|line| line.trim() == "dns:") {
            out.insert(at + 1, format!("  fake-ip-range6: \"{}\"", FORK_FAKE_IP_RANGE6));
            warnings.push(
                "F3: added dns.fake-ip-range6 fd99:1234::1/64 (ULA fake-ip v6 pool, no 198.18 fingerprint)"
                    .to_string(),
            );
        }
    }

    if !tun_device_id_present {
        warnings.push(
            format!(
                "no tun.interface-name was present; fork core will use its default device-id {FORK_TUN_DEVICE_ID}"
            ),
        );
    }

    let yaml = format!("{}\n", out.join("\n").trim_end_matches('\n'));
    let mut violations = check(&yaml);
    if !violations.is_empty() {
        warnings.extend(violations.drain(..).map(|v| format!("translated config invariant: {v}")));
    }
    Translated { yaml, warnings }
}

/// First pass: find every proxy whose `type` clash-rs does not support, and say so explicitly.
fn unsupported_http_proxies(lines: &[&str], warnings: &mut Vec<String>) -> Vec<String> {
    let mut dropped = Vec::new();
    let mut section = String::new();
    let mut current_name: Option<String> = None;
    for line in lines {
        let trimmed = line.trim();
        if !line.starts_with([' ', '\t', '#']) {
            if let Some(name) = trimmed.strip_suffix(':') {
                section = name.to_string();
                current_name = None;
            } else {
                section.clear();
            }
        }
        if section != "proxies" {
            continue;
        }
        if let Some(name) = trimmed.strip_prefix("- name:") {
            current_name = Some(name.trim().trim_matches('"').to_string());
        } else if trimmed.starts_with("type: http") {
            let name = current_name.clone().unwrap_or_else(|| "(unnamed)".to_string());
            dropped.push(name.clone());
            warnings.push(format!(
                "unsupported proxy {name}: clash-rs 0.14.1 has no `http` proxy type \
                 (only direct/reject/ss/socks5/...); the proxy and its group entries were removed"
            ));
            current_name = None;
        }
    }
    dropped
}

/// Invariants the translated file must satisfy before it is ever written or handed to clash-rs.
pub fn check(yaml: &str) -> Vec<String> {
    let mut violations = Vec::new();
    let lines: Vec<&str> = yaml.lines().collect();

    if !yaml.ends_with('\n') {
        violations.push("file must end with a newline".to_string());
    }
    // G2: `tun.route-address` is the fork's declarative TUN route set, not a `route add` entry.
    // Its IPv4 default is needed so adding ::/0 does not drop the IPv4 takeover.
    if let Some(line) = lines.iter().find(|line| {
        !line.trim_start().starts_with("route-address:")
            && line
                .split(|c: char| !(c.is_ascii_digit() || c == '.'))
                .any(|token| token == "0.0.0.0")
    }) {
        violations.push(format!("0.0.0.0 must never appear: {}", line.trim()));
    }
    let gateway_v6 = lines.iter().filter(|line| line.trim().starts_with("gateway-v6:")).count();
    // v5.1: the v6 trio is conditional on the app-level `ipv6`. Once it is present without `ipv6: true` the
    // file is the blackhole config of B4; once it is absent with `ipv6: true` the tunnel silently carries no v6.
    let ipv6_on = lines.iter().any(|line| line.trim() == "ipv6: true");
    if ipv6_on {
        if gateway_v6 != 1 {
            violations.push(format!("tun.gateway-v6 must appear exactly once, found {gateway_v6}"));
        }
    } else if gateway_v6 != 0 {
        violations.push(format!(
            "tun.gateway-v6 must not appear while ipv6 is off, found {gateway_v6}"
        ));
    }
    let route_address = lines.iter().filter(|line| line.trim().starts_with("route-address:")).count();
    if route_address != 1 {
        violations.push(format!("tun.route-address must appear exactly once, found {route_address}"));
    } else if let Some(line) = lines.iter().find(|line| line.trim().starts_with("route-address:")) {
        let has_v6 = line.contains("::/0");
        if ipv6_on && !has_v6 {
            violations.push("tun.route-address must contain ::/0 while ipv6 is on".to_string());
        }
        if !ipv6_on && has_v6 {
            violations.push(format!(
                "tun.route-address must not carry ::/0 while ipv6 is off: {}",
                line.trim()
            ));
        }
        if !line.contains("0.0.0.0/0") {
            violations.push("tun.route-address must keep the IPv4 default 0.0.0.0/0".to_string());
        }
    }
    let fake_pool6 = lines.iter().filter(|line| line.trim().starts_with("fake-ip-range6:")).count();
    if ipv6_on && fake_pool6 != 1 {
        violations.push(format!("dns.fake-ip-range6 must appear exactly once while ipv6 is on, found {fake_pool6}"));
    }
    if !ipv6_on && fake_pool6 != 0 {
        violations.push(format!(
            "dns.fake-ip-range6 must not appear while ipv6 is off, found {fake_pool6}"
        ));
    }
    let controllers: Vec<&&str> =
        lines.iter().filter(|line| line.starts_with("external-controller:")).collect();
    match controllers.as_slice() {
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
        _ => violations.push("external-controller must appear exactly once".to_string()),
    }
    let secrets = lines.iter().filter(|line| line.trim_start().starts_with("secret:")).count();
    if secrets != controllers.len() {
        violations.push(format!("secret appears {secrets} times, expected {}", controllers.len()));
    }
    if !lines.iter().any(|line| line.trim() == "auto-detect-interface: true") {
        violations.push("tun.auto-detect-interface: true is required as the fallback".to_string());
    }
    let device_ids = lines.iter().filter(|line| line.trim().starts_with("device-id:")).count();
    if device_ids > 1 {
        violations.push(format!("tun.device-id appears {device_ids} times"));
    }
    let Some(rules_at) = lines.iter().position(|line| line.trim() == "rules:") else {
        violations.push("no rules: block".to_string());
        return violations;
    };
    let rules: Vec<&str> = lines[rules_at + 1..]
        .iter()
        .copied()
        .filter(|line| line.trim_start().starts_with("- "))
        .collect();
    if rules.last().map(|line| line.trim_start().starts_with("- MATCH,")) != Some(true) {
        violations.push("MATCH must be the last rule".to_string());
    }
    for forbidden in [
        "find-process-mode:",
        "fake-ip-filter-mode:",
        "    type: http\n",
    ] {
        if yaml.contains(forbidden) {
            violations.push(format!("unsupported field survived translation: {forbidden}"));
        }
    }
    violations
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::LocalEgressConfig;
    use crate::render::{render, ControllerBinding, RenderInput};

    fn rendered(edit: impl FnOnce(&mut LocalEgressConfig)) -> String {
        let mut cfg = LocalEgressConfig::default();
        edit(&mut cfg);
        let binding = ControllerBinding::new(9090, "0123456789abcdef0123456789abcdef");
        let mut input = RenderInput::new(&cfg);
        input.controller = Some(&binding);
        render(&input).yaml
    }

    #[test]
    fn translates_tun_adapter_name_and_strips_unsupported_fields_with_warnings() {
        let mut cfg = LocalEgressConfig::default();
        cfg.dns.direct_dns = vec!["223.5.5.5".into(), "119.29.29.29".into()];
        cfg.dns.agent_compat.enabled = true;
        cfg.rules.direct_processes = vec!["xray.exe".into()];
        // The live rule set names the domestic apps the user pinned by hand; the fixture mirrors it so the v5.1
        // ordering ("QUIC reject after the user's DIRECT apps") is proven on a real translation.
        cfg.rules.custom = vec![serde_json::json!({"type": "process", "value": "Doubao.exe", "action": "DIRECT"})];
        let source = rendered(|c| *c = cfg);
        assert!(crate::render::check(&source).is_empty());

        let translated = translate(&source);
        if let Ok(path) = std::env::var("LE_CLASHRS_TRANSLATED_OUT") {
            let _ = std::fs::write(path, &translated.yaml);
        }
        assert!(check(&translated.yaml).is_empty(), "{:?}", check(&translated.yaml));
        assert!(translated.yaml.contains(&format!("  device-id: \"{FORK_TUN_DEVICE_ID}\"")));
        assert!(!translated.yaml.contains("  interface-name: \"Meta\""));
        assert!(!translated.yaml.contains("198.18.0.1/16"));
        assert!(translated.yaml.contains("  fake-ip-range: 100.99.0.1/16"));
        assert!(!translated.yaml.contains("  fake-ip-range6:"), "v5.1: v4-only means no v6 pool");
        assert!(!translated.yaml.contains("find-process-mode:"));
        assert!(!translated.yaml.contains("fake-ip-filter-mode:"));
        // Four translation/omission warnings, all named explicitly.
        assert!(translated.warnings.iter().any(|w| w.contains("find-process-mode")));
        assert!(translated.warnings.iter().any(|w| w.contains("fake-ip-filter-mode")));
        assert!(translated.warnings.iter().any(|w| w.contains("device-id")));
        assert!(translated.warnings.iter().any(|w| w.contains("tun.stack=gvisor")));
        // The four translation concerns survive unchanged.
        for marker in [
            "+.claude.ai",
            "100.99.0.1/16",
            "https://1.1.1.1/dns-query#PROXY",
            "GEOSITE,cn,DIRECT",
            "PROCESS-NAME,",
            "MATCH,PROXY",
            // v6.1.5: the generic Tailscale bypass survives translation unchanged, split around the
            // fork's 100.99.0.0/16 pool so the pool stays inside the TUN.
            "+.ts.net",
            "100.100.100.100",
            "DOMAIN-SUFFIX,ts.net,DIRECT",
            "100.100.0.0/14",
        ] {
            assert!(translated.yaml.contains(marker), "missing {marker}");
        }
        assert!(!translated.yaml.contains("    - 100.64.0.0/10\n"), "{}", translated.yaml);
        // v5.1: the domestic resolvers are pinned, and the QUIC reject sits below the user's own DIRECT app.
        for pin in ["  - IP-CIDR,223.5.5.5/32,DIRECT,no-resolve", "  - IP-CIDR,119.29.29.29/32,DIRECT,no-resolve"] {
            assert!(translated.yaml.contains(pin), "missing {pin}");
        }
        let doubao = translated
            .yaml
            .find("PROCESS-NAME,Doubao.exe,DIRECT")
            .expect("the custom direct app is rendered");
        let quic = translated.yaml.find(crate::render::QUIC_REJECT).expect("the QUIC reject is rendered");
        assert!(doubao < quic, "the user's DIRECT app must precede the QUIC reject");
    }

    #[test]
    fn an_ipv6_file_gets_an_explicit_tun_ipv6_gateway_and_pool() {
        let source = rendered(|cfg| cfg.ip.ipv6 = true);
        let translated = translate(&source);
        assert!(translated.yaml.contains("ipv6: true"));
        assert!(translated.yaml.contains("  gateway-v6: \"fd99:1234::1/64\""));
        assert!(translated.yaml.contains("  fake-ip-range6: \"fd99:1234::1/64\""));
        assert!(translated.yaml.contains("::/0"));
        assert!(translated.warnings.iter().any(|w| w.contains("gateway-v6")));
        assert!(check(&translated.yaml).is_empty(), "{:?}", check(&translated.yaml));
    }

    /// v5.1: with the app-level IPv6 off the fork TUN must carry **no** v6 at all. The unconditional trio of
    /// the first cut was the B4 blackhole: 1488 `os error 10022` dials to `[2409:…]:443` in eleven minutes.
    #[test]
    fn a_v4_only_tunnel_gets_no_v6_route_gateway_or_pool() {
        let source = rendered(|_| {});
        assert!(source.contains("ipv6: false"), "the app config really leaves IPv6 off");
        let translated = translate(&source);
        assert!(translated.yaml.contains("ipv6: false"));
        assert!(!translated.yaml.contains("gateway-v6"), "{}", translated.yaml);
        assert!(!translated.yaml.contains("::/0"), "{}", translated.yaml);
        assert!(!translated.yaml.contains("fake-ip-range6"), "{}", translated.yaml);
        assert!(
            translated.yaml.contains(&format!("  route-address: {FORK_ROUTE_ADDRESS_V4}")),
            "{}",
            translated.yaml
        );
        assert!(translated.yaml.contains("0.0.0.0/0"), "the IPv4 takeover is not dropped");
        // The warnings still say what was decided, and why.
        assert!(translated
            .warnings
            .iter()
            .any(|w| w.contains("route-address") && w.contains("IPv4 only")));
        assert!(translated.warnings.iter().all(|w| !w.contains("G2: added tun.gateway-v6")));
        assert!(check(&translated.yaml).is_empty(), "{:?}", check(&translated.yaml));
        // G1 now reads a v4-only pool out of this very segment, so evidence and file agree.
        assert_eq!(
            crate::audit::fake_ip_pool_from_core_yaml(
                crate::config::CoreKind::ClashRs,
                &translated.yaml
            )
            .unwrap()
            .label(),
            "100.99.0.0/16"
        );
        // A v6 trio smuggled back in is refused by the translator's own invariant pass.
        let smuggled = translated
            .yaml
            .replace("tun:\n", "tun:\n  gateway-v6: \"fd99:1234::1/64\"\n");
        assert!(check(&smuggled).iter().any(|v| v.contains("gateway-v6 must not appear")));
        let smuggled_route = translated
            .yaml
            .replace(FORK_ROUTE_ADDRESS_V4, FORK_ROUTE_ADDRESS);
        assert!(check(&smuggled_route).iter().any(|v| v.contains("must not carry ::/0")));
    }

    #[test]
    fn http_fallback_proxy_is_refused_loudly_and_removed_from_its_group() {
        let source = rendered(|cfg| {
            cfg.upstream.fallbacks.push(crate::config::FallbackUpstream {
                kind: Some(crate::config::UpstreamKind::Http),
                host: "127.0.0.1".into(),
                port: 7890,
                ..Default::default()
            });
        });
        let translated = translate(&source);
        assert!(!translated.yaml.contains("type: http"));
        assert!(!translated.yaml.contains("Upstream-2"));
        assert!(translated.warnings.iter().any(|w| w.contains("unsupported proxy Upstream-2")));
        assert!(check(&translated.yaml).is_empty());
    }

    #[test]
    fn controller_and_secrets_stay_loopback_only() {
        let source = rendered(|_| {});
        let translated = translate(&source);
        assert!(translated.yaml.contains("external-controller: 127.0.0.1:9090"));
        assert!(translated.yaml.contains("secret: \"0123456789abcdef0123456789abcdef\""));
        assert!(translated.warnings.iter().all(|w| !w.contains("0123456789abcdef")));
    }
}
