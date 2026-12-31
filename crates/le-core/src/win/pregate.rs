//! The pre-gate that stops a takeover from deadlocking the whole machine.
//!
//! Root cause (2026-12-31, `mihomo.log` and the 2027-01-01 field reading): with DNS pointing at `198.18.0.2`
//! (a rival TUN's fake-ip pool) and the default route on that same rival adapter, our core was spawned anyway
//! and pushed traffic at `198.18.0.x` — addresses only the rival understands, with the return path held by the
//! rival's route. Every connection timed out and the machine looked dead offline. There was no check before the
//! core was spawned on the **boot** path at all: the service is `Automatic`, the persisted intent said
//! "takeover", and so every reboot walked straight into the wall.
//!
//! This module is that check. It is **read-only** and it never removes anything: when a rival still holds the
//! fake-ip pool or the default route, the supervisor must stay in standby and wait for the user to delete the
//! other tunnel. Nothing here kills, disables or reconfigures a foreign adapter.
//!
//! Red lines honoured:
//! * no force-takeover switch — a hit is always standby, never "continue anyway";
//! * the only literal range is `198.18.0.0/15`, the fake-ip industry-standard block. No machine prefix, no
//!   adapter name, no ifIndex, no process name, no port, no domain is baked in;
//! * every verdict is derived from the live route table / adapter DNS / the existing rival-tun probe, and our
//!   own adapter and loopback are always allowed through;
//! * Tailscale is never a rival: the caller passes the rival list that already excludes it, and the fallback
//!   heuristic below repeats the exclusion.

use std::net::Ipv4Addr;

/// The fake-ip block several TUN cores hand out. Industry standard, identical on every machine.
pub const FAKE_IP_BLOCK: &str = "198.18.0.0/15";

/// Why a takeover must not spawn the core right now.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Refusal {
    /// The default route leaves through a foreign tunnel adapter.
    ForeignDefaultRoute { device: String },
    /// A live adapter's DNS resolver sits inside the fake-ip pool that is not ours.
    ForeignFakeIpDns { device: String, resolver: String },
    /// A rival TUN is up (the existing rival-tun probe already proved it).
    ForeignTunUp { device: String },
}

impl Refusal {
    /// The device name, for the user-facing reason and the evidence line.
    pub fn device(&self) -> &str {
        match self {
            Refusal::ForeignDefaultRoute { device }
            | Refusal::ForeignFakeIpDns { device, .. }
            | Refusal::ForeignTunUp { device } => device,
        }
    }

    /// Stable machine word for the evidence stream.
    pub fn reason(&self) -> &'static str {
        match self {
            Refusal::ForeignDefaultRoute { .. } => "foreign-default-route",
            Refusal::ForeignFakeIpDns { .. } => "foreign-fake-ip-dns",
            Refusal::ForeignTunUp { .. } => "foreign-tun-up",
        }
    }

    /// Plain-language sentence the UI and `status.takeover.reason` show. The device name is whatever the
    /// system reported — never a name this module invented.
    pub fn explain(&self) -> String {
        let name = self.device();
        match self {
            Refusal::ForeignDefaultRoute { .. } => format!(
                "{name} 还握着默认路由。现在接管会把流量全发进对面的假 IP 池，整机断网；先删掉对面 TUN 再接管。"
            ),
            Refusal::ForeignFakeIpDns { resolver, .. } => format!(
                "{name} 的 DNS 指向对面的假 IP 池（{resolver}）。现在接管会把流量发进假地址，整机断网；先删掉对面 TUN 再接管。"
            ),
            Refusal::ForeignTunUp { .. } => format!(
                "{name} 这张外部 TUN 还在线，现在接管会跟它抢路由和 53 端口，整机断网；先删掉对面 TUN 再接管。"
            ),
        }
    }
}

/// The verdict the supervisor acts on.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Verdict {
    /// Clean machine: the core may be spawned.
    Clear,
    /// A rival still holds the pool or the route: stay in standby.
    Refuse(Refusal),
}

impl Verdict {
    pub fn is_clear(&self) -> bool {
        matches!(self, Verdict::Clear)
    }
}

/// Is this IPv4 address inside `198.18.0.0/15`? Pure, unit-tested, no machine state.
pub fn in_fake_ip_pool(address: Ipv4Addr) -> bool {
    let octets = address.octets();
    // 198.18.0.0/15 covers 198.18.x.x and 198.19.x.x.
    octets[0] == 198 && (octets[1] == 18 || octets[1] == 19)
}

/// Parse a dotted resolver string and test it. Non-IPv4 input (a v6 resolver, a hostname) is never in the pool.
pub fn resolver_in_fake_ip_pool(text: &str) -> bool {
    text.trim().parse::<Ipv4Addr>().map(in_fake_ip_pool).unwrap_or(false)
}

/// Is `candidate` our own adapter? Compared on the prefix so a `LocalEgress-TUN #2` rename by Windows still
/// counts as ours, and the caller's own tunnel name is checked as well.
pub fn is_our_adapter(name: &str, ours: &str) -> bool {
    let lower = name.trim().to_ascii_lowercase();
    if !lower.is_empty() && !ours.trim().is_empty() && lower == ours.trim().to_ascii_lowercase() {
        return true;
    }
    lower.starts_with("localegress-tun")
}

/// Is this the loopback pseudo interface?
pub fn is_loopback(name: &str) -> bool {
    name.trim().to_ascii_lowercase().contains("loopback")
}

/// Heuristic for "this is a tunnel adapter, not a physical NIC". Deliberately generic: no specific product name
/// is required to match. Physical adapters (Ethernet / WLAN / 以太网 / 无线) are never treated as tunnels.
pub fn looks_like_tunnel(name: &str) -> bool {
    let lower = name.trim().to_ascii_lowercase();
    if lower.is_empty() || is_loopback(&lower) {
        return false;
    }
    // Physical / non-tunnel names we must never block.
    for physical in ["ethernet", "wlan", "wi-fi", "wifi", "以太", "无线", "本地连接"] {
        if lower.contains(physical) {
            return false;
        }
    }
    // Generic tunnel vocabulary shared by many products, none of them required. Tailscale is deliberately NOT
    // listed: it is a legitimate VPN we must never block, and the rival-tun probe excludes it separately.
    for tunnel in ["tun", "tap", "wintun", "tunnel", "vpn", "meta", "sing-box", "clash"] {
        if lower.contains(tunnel) {
            return true;
        }
    }
    false
}

/// Decide from facts the caller gathered from the live system. Pure and fully unit-tested: the supervisor feeds
/// real readings, the tests feed fixtures, and both get the same verdict.
///
/// * `ours` — the tunnel name this run's core will create (`LocalEgress-TUN` under the fork).
/// * `default_route_device` — the interface alias carrying the winning internet route, empty when none.
/// * `foreign_tun_device` — the rival-tun probe's finding, empty when no rival is up. The probe already
///   excludes Tailscale and the configured allow-list, so this string is trustworthy as-is.
/// * `dns_readings` — `(interface alias, resolver)` pairs for every live adapter.
pub fn decide(
    ours: &str,
    default_route_device: &str,
    foreign_tun_device: &str,
    dns_readings: &[(String, String)],
) -> Verdict {
    // 1. A rival TUN that is up is the strongest signal and the one the kill flow already understands: two
    //    Wintun adapters fight over the default route and the port-53 hijack, and neither product notices.
    if !foreign_tun_device.trim().is_empty() && !is_our_adapter(foreign_tun_device, ours) {
        return Verdict::Refuse(Refusal::ForeignTunUp {
            device: foreign_tun_device.trim().to_string(),
        });
    }
    // 2. DNS pointing into a fake-ip pool that is not ours: spawning the core would push traffic at addresses
    //    only the rival can resolve, which is exactly the deadlock from the log.
    for (device, resolver) in dns_readings {
        if is_our_adapter(device, ours) || is_loopback(device) {
            continue;
        }
        if resolver_in_fake_ip_pool(resolver) {
            return Verdict::Refuse(Refusal::ForeignFakeIpDns {
                device: device.clone(),
                resolver: resolver.trim().to_string(),
            });
        }
    }
    // 3. The winning internet route sits on a foreign tunnel adapter. Kept last: the two checks above already
    //    name the usual cause, and this one only fires when the rival is up without a rival-tun reading (for
    //    example an adapter that appeared between two ticks).
    if !default_route_device.trim().is_empty()
        && !is_our_adapter(default_route_device, ours)
        && looks_like_tunnel(default_route_device)
    {
        return Verdict::Refuse(Refusal::ForeignDefaultRoute {
            device: default_route_device.trim().to_string(),
        });
    }
    Verdict::Clear
}

#[cfg(test)]
mod tests {
    use super::*;

    const OURS: &str = "LocalEgress-TUN";

    #[test]
    fn the_fake_ip_block_is_exactly_198_18_0_0_15() {
        assert!(in_fake_ip_pool("198.18.0.2".parse().unwrap()));
        assert!(in_fake_ip_pool("198.18.0.19".parse().unwrap()));
        assert!(in_fake_ip_pool("198.19.255.255".parse().unwrap()));
        assert!(!in_fake_ip_pool("198.17.255.255".parse().unwrap()));
        assert!(!in_fake_ip_pool("198.20.0.1".parse().unwrap()));
        assert!(!in_fake_ip_pool("192.168.1.1".parse().unwrap()));
        assert!(!in_fake_ip_pool("8.8.8.8".parse().unwrap()));
    }

    #[test]
    fn only_ipv4_literals_count_as_pool_resolvers() {
        assert!(resolver_in_fake_ip_pool("198.18.0.2"));
        assert!(resolver_in_fake_ip_pool(" 198.19.0.1 "));
        assert!(!resolver_in_fake_ip_pool("fe80::1"));
        assert!(!resolver_in_fake_ip_pool("dns.local"));
        assert!(!resolver_in_fake_ip_pool(""));
    }

    #[test]
    fn our_own_adapter_and_loopback_are_always_allowed() {
        assert!(is_our_adapter("LocalEgress-TUN", OURS));
        assert!(is_our_adapter("localegress-tun #2", OURS));
        // A config that names some other tunnel still counts as ours: the caller says what our tunnel is.
        assert!(is_our_adapter("Whatever Tunnel", "Whatever Tunnel"));
        assert!(!is_our_adapter("Meta Tunnel", OURS));
        assert!(is_loopback("Loopback Pseudo-Interface 1"));
    }

    #[test]
    fn physical_nics_are_never_treated_as_tunnels() {
        for name in ["以太网", "Ethernet", "WLAN", "Wi-Fi", "本地连接"] {
            assert!(!looks_like_tunnel(name), "{name} must never be blocked");
        }
        for name in ["Meta Tunnel", "SomeVPN tun", "WireGuard Tunnel"] {
            assert!(looks_like_tunnel(name), "{name} is a tunnel");
        }
        // Red line: Tailscale is a legitimate VPN, never a rival.
        assert!(!looks_like_tunnel("Tailscale"), "Tailscale is whitelisted, never a rival");
    }

    #[test]
    fn a_clean_machine_is_clear() {
        let dns = vec![("以太网".to_string(), "192.168.1.1".to_string())];
        assert_eq!(decide(OURS, "以太网", "", &dns), Verdict::Clear);
        // Our own adapter holding the route and a real resolver is also clear.
        let own = vec![(OURS.to_string(), "198.18.0.2".to_string())];
        assert_eq!(decide(OURS, OURS, "", &own), Verdict::Clear);
        // The default route leaving via Tailscale is legitimate and must not be refused.
        let ts = vec![("Tailscale".to_string(), "100.100.100.100".to_string())];
        assert_eq!(decide(OURS, "Tailscale", "", &ts), Verdict::Clear);
    }

    /// The field case from 2027-01-01: Meta up, Meta DNS, Meta on the default route.
    #[test]
    fn the_field_case_refuses() {
        let dns = vec![
            ("以太网".to_string(), "192.168.1.1".to_string()),
            ("Meta".to_string(), "198.18.0.2".to_string()),
        ];
        match decide(OURS, "Meta", "Meta", &dns) {
            Verdict::Refuse(refusal) => {
                assert_eq!(refusal.reason(), "foreign-tun-up");
                assert_eq!(refusal.device(), "Meta");
                let text = refusal.explain();
                assert!(text.contains("Meta"), "{text}");
                assert!(text.contains("先删掉对面 TUN 再接管"), "{text}");
            }
            other => panic!("expected a refusal, got {other:?}"),
        }
    }

    #[test]
    fn fake_ip_dns_on_a_foreign_adapter_refuses() {
        let dns = vec![
            ("以太网".to_string(), "192.168.1.1".to_string()),
            ("Meta".to_string(), "198.18.0.2".to_string()),
        ];
        match decide(OURS, "以太网", "", &dns) {
            Verdict::Refuse(Refusal::ForeignFakeIpDns { device, resolver }) => {
                assert_eq!(device, "Meta");
                assert_eq!(resolver, "198.18.0.2");
            }
            other => panic!("expected refusal, got {other:?}"),
        }
    }

    #[test]
    fn a_foreign_default_route_on_a_tunnel_refuses() {
        let dns = vec![("Meta Tunnel".to_string(), "223.5.5.5".to_string())];
        match decide(OURS, "Meta Tunnel", "", &dns) {
            Verdict::Refuse(Refusal::ForeignDefaultRoute { device }) => assert_eq!(device, "Meta Tunnel"),
            other => panic!("expected refusal, got {other:?}"),
        }
    }

    #[test]
    fn a_physical_default_route_with_clean_dns_is_clear() {
        let dns = vec![("以太网".to_string(), "192.168.1.1".to_string())];
        assert_eq!(decide(OURS, "以太网", "", &dns), Verdict::Clear);
    }

    /// The red line as a test: the production half must not learn this machine's specifics.
    #[test]
    fn the_pregate_carries_no_machine_specific_value() {
        let source = include_str!("pregate.rs");
        let production = source.split("#[cfg(test)]").next().expect("a production half");
        for banned in ["ifIndex 8", "ifIndex 43", "11808", "xray.exe", "SpeedLink"] {
            assert!(!production.contains(banned), "{banned} must not be baked in");
        }
        assert!(production.contains(FAKE_IP_BLOCK), "the only literal range is the fake-ip block");
    }
}
