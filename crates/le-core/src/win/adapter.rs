//! Network adapters through `GetAdaptersAddresses`.
//!
//! Contract §5 / §10: the shipped build learned its adapters by parsing `Get-NetAdapter` and
//! `Get-NetIPConfiguration`. This module answers the same questions from `iphlpapi` directly, in one
//! syscall, with no child process and no text parsing.
//!
//! Field names mirror the status snapshot (`outboundInterface`, `hotspotAdapter`) so a caller never has to
//! translate between two vocabularies.

use std::net::Ipv4Addr;

use windows_sys::Win32::NetworkManagement::IpHelper::{
    GetAdaptersAddresses, GAA_FLAG_INCLUDE_GATEWAYS, GAA_FLAG_SKIP_ANYCAST, GAA_FLAG_SKIP_DNS_SERVER,
    GAA_FLAG_SKIP_MULTICAST, IP_ADAPTER_ADDRESSES_LH, IP_ADAPTER_GATEWAY_ADDRESS_LH,
    IP_ADAPTER_UNICAST_ADDRESS_LH,
};
use windows_sys::Win32::NetworkManagement::Ndis::IfOperStatusUp;
use windows_sys::Win32::Networking::WinSock::{AF_INET, SOCKADDR_INET};

use super::{from_ansi, from_wide, ipv4_from_network_order, WinError};

/// `IF_TYPE_IEEE80211` — Wi-Fi. Declared here because `windows-sys` does not export it.
const IF_TYPE_IEEE80211: u32 = 71;
/// `ERROR_BUFFER_OVERFLOW`.
const ERROR_BUFFER_OVERFLOW: u32 = 111;
/// The ICS soft-AP subnet this project treats as "the hotspot".
pub const HOTSPOT_PREFIX: [u8; 3] = [192, 168, 137];

/// One IPv4-capable adapter, as the supervisor and the GUI need it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AdapterInfo {
    /// `FriendlyName`, e.g. `Ethernet` — what the user sees and what `localegress.json` names.
    pub name: String,
    /// Driver description, the fallback when two adapters share a friendly name.
    pub description: String,
    /// `AdapterName`, the adapter's stable id in braces (the GUID the PnP `InstanceId` ends with).
    ///
    /// A Wintun adapter created from the same name reuses the same GUID, so this is **not** proof of a new
    /// adapter on its own; it is the identity a reader needs to tie an `SWD\WINTUN\{…}` device node to the
    /// adapter the IP stack shows.
    pub guid: String,
    /// `Ipv4IfIndex`, the index `route add ... if <n>` uses.
    pub if_index: u32,
    pub is_up: bool,
    pub is_wireless: bool,
    pub ipv4: Option<Ipv4Addr>,
    pub prefix_len: u8,
    pub gateway: Option<Ipv4Addr>,
}

impl AdapterInfo {
    /// Contract §5: the hotspot adapter is the one holding a `192.168.137.x` address.
    pub fn is_hotspot(&self) -> bool {
        self.ipv4.is_some_and(is_hotspot_ip)
    }
}

/// `192.168.137.0/24` membership, the Windows ICS soft-AP default.
pub fn is_hotspot_ip(ip: Ipv4Addr) -> bool {
    let octets = ip.octets();
    octets[..3] == HOTSPOT_PREFIX
}

/// Whether this adapter is *this project's own tunnel adapter*: it carries the configured TUN name and
/// its driver description names a userspace tunnel.
///
/// The real machine reports `"Meta Tunnel"` for the Wintun adapter mihomo creates — the description never
/// contains the word "Wintun" — so both spellings are accepted. A physical NIC, a Tailscale or WireGuard
/// adapter, or any adapter with a different name is never ours.
///
/// **State is deliberately not part of this test.** The leftover that blocks a restart can be `Up` with an
/// address, exactly as the field log showed (`Name=Meta Status=Up ifIndex=35 "Meta Tunnel"`); insisting on
/// "down or address-less" is what let 2.2.13 miss it. Whether it may be removed is the caller's decision,
/// taken only when no core of ours is running.
pub fn is_our_tunnel(info: &AdapterInfo, tun_name: &str) -> bool {
    let wanted = tun_name.trim();
    if wanted.is_empty() || !info.name.eq_ignore_ascii_case(wanted) {
        return false;
    }
    let description = info.description.to_ascii_lowercase();
    description.contains("wintun") || description.contains("meta tunnel")
}

/// Whether the tunnel in the snapshot is one *this* core created, rather than an adapter already present
/// before the spawn.
///
/// `baseline` is the adapter's `if_index` recorded immediately before the start (after any cleanup). A core
/// cannot take over an existing Wintun adapter — `CreateAdapter` fails with "file already exists" — so a
/// serving tunnel must carry a different index. A pre-existing adapter that happens to be `Up` with an
/// address is therefore *not* proof of a working start; it is the leftover itself.
pub fn tun_is_fresh(baseline: Option<u32>, current: Option<u32>, is_up: bool, has_ipv4: bool) -> bool {
    let Some(index) = current else {
        return false;
    };
    if !is_up || !has_ipv4 {
        return false;
    }
    match baseline {
        Some(old) => index != old,
        None => true,
    }
}

/// Every IPv4-capable adapter, including ones that are down, in system order.
pub fn list() -> Result<Vec<AdapterInfo>, WinError> {
    let flags = GAA_FLAG_INCLUDE_GATEWAYS
        | GAA_FLAG_SKIP_ANYCAST
        | GAA_FLAG_SKIP_MULTICAST
        | GAA_FLAG_SKIP_DNS_SERVER;
    let mut size: u32 = 15 * 1024;

    for _attempt in 0..3 {
        // 8-byte units keep the buffer aligned for the adapter structs, which contain pointers.
        let units = (size as usize).div_ceil(8) + 256;
        let mut buffer = vec![0u64; units];
        // SAFETY: the buffer is valid for `units * 8` bytes and `size` is its true length.
        let code = unsafe {
            GetAdaptersAddresses(
                u32::from(AF_INET),
                flags,
                std::ptr::null(),
                buffer.as_mut_ptr().cast::<IP_ADAPTER_ADDRESSES_LH>(),
                &mut size,
            )
        };
        match code {
            // SAFETY: the call succeeded, so the buffer holds a valid adapter list; the walk copies every
            // string it reads, so the buffer may be dropped right after.
            0 => return Ok(unsafe { collect(buffer.as_ptr().cast::<IP_ADAPTER_ADDRESSES_LH>()) }),
            ERROR_BUFFER_OVERFLOW => continue,
            other => return Err(WinError::new(other, "GetAdaptersAddresses(AF_INET)")),
        }
    }
    Err(WinError::new(ERROR_BUFFER_OVERFLOW, "GetAdaptersAddresses(AF_INET) kept reporting a short buffer"))
}

/// Walk the linked list the API filled in.
///
/// # Safety
/// `head` must point at a list produced by a successful `GetAdaptersAddresses` call whose buffer is still
/// alive.
unsafe fn collect(head: *const IP_ADAPTER_ADDRESSES_LH) -> Vec<AdapterInfo> {
    let mut out = Vec::new();
    let mut node = head;
    while !node.is_null() {
        // SAFETY: `node` is a live entry of the list.
        let entry = unsafe { &*node };

        let ipv4 = unsafe { first_ipv4(entry.FirstUnicastAddress) };
        let gateway = unsafe { first_gateway(entry.FirstGatewayAddress) };

        out.push(AdapterInfo {
            // SAFETY: the API fills these pointers with NUL-terminated strings owned by the buffer.
            name: unsafe { from_wide(entry.FriendlyName) },
            description: unsafe { from_wide(entry.Description) },
            guid: unsafe { from_ansi(entry.AdapterName.cast::<u8>()) },
            if_index: unsafe { entry.Anonymous1.Anonymous.IfIndex },
            is_up: entry.OperStatus == IfOperStatusUp,
            is_wireless: entry.IfType == IF_TYPE_IEEE80211,
            ipv4: ipv4.map(|(ip, _)| ip),
            prefix_len: ipv4.map(|(_, prefix)| prefix).unwrap_or(0),
            gateway,
        });
        node = entry.Next;
    }
    out
}

/// First IPv4 unicast address and its prefix length.
///
/// # Safety
/// Every `Next`/`Address.lpSockaddr` pointer in the list must be null or valid, as guaranteed by the API.
unsafe fn first_ipv4(mut node: *const IP_ADAPTER_UNICAST_ADDRESS_LH) -> Option<(Ipv4Addr, u8)> {
    while !node.is_null() {
        // SAFETY: `node` is a live list entry.
        let entry = unsafe { &*node };
        if let Some(ip) = unsafe { sockaddr_ipv4(&entry.Address) } {
            return Some((ip, entry.OnLinkPrefixLength));
        }
        node = entry.Next;
    }
    None
}

/// First IPv4 gateway.
///
/// # Safety
/// Same contract as [`first_ipv4`].
unsafe fn first_gateway(mut node: *const IP_ADAPTER_GATEWAY_ADDRESS_LH) -> Option<Ipv4Addr> {
    while !node.is_null() {
        // SAFETY: `node` is a live list entry.
        let entry = unsafe { &*node };
        if let Some(ip) = unsafe { sockaddr_ipv4(&entry.Address) } {
            return Some(ip);
        }
        node = entry.Next;
    }
    None
}

/// Decode a `SOCKET_ADDRESS` that holds an IPv4 sockaddr.
///
/// # Safety
/// `address.lpSockaddr` must be null or point at a readable `SOCKADDR` of the stated length.
unsafe fn sockaddr_ipv4(address: &windows_sys::Win32::Networking::WinSock::SOCKET_ADDRESS) -> Option<Ipv4Addr> {
    if address.lpSockaddr.is_null() || address.iSockaddrLength < 8 {
        return None;
    }
    // SAFETY: the pointer is non-null and the API guarantees at least `iSockaddrLength` bytes.
    let family = unsafe { (*address.lpSockaddr).sa_family };
    if family != AF_INET {
        return None;
    }
    let sockaddr = unsafe { &*address.lpSockaddr.cast::<windows_sys::Win32::Networking::WinSock::SOCKADDR_IN>() };
    Some(Ipv4Addr::from(ipv4_from_network_order(
        unsafe { sockaddr.sin_addr.S_un.S_addr },
    )))
}

/// Look an adapter up by friendly name first, then by description (both case-insensitive).
pub fn find_by_name(name: &str) -> Result<Option<AdapterInfo>, WinError> {
    let wanted = name.trim();
    if wanted.is_empty() {
        return Ok(None);
    }
    let adapters = list()?;
    if let Some(found) = adapters.iter().find(|a| a.name.eq_ignore_ascii_case(wanted)) {
        return Ok(Some(found.clone()));
    }
    Ok(adapters.into_iter().find(|a| a.description.eq_ignore_ascii_case(wanted)))
}

/// The adapter holding the `192.168.137.x` address, if the soft AP is up.
pub fn hotspot() -> Result<Option<AdapterInfo>, WinError> {
    Ok(list()?.into_iter().find(AdapterInfo::is_hotspot))
}

/// Adapter by `Ipv4IfIndex`.
pub fn by_index(if_index: u32) -> Result<Option<AdapterInfo>, WinError> {
    Ok(list()?.into_iter().find(|a| a.if_index == if_index))
}

/// Friendly names that are never reported as a rival tunnel: ours, the physical NIC the tunnel rides on, and
/// the mesh/VPN adapters whose presence is normal. Compared case-insensitively.
pub const RIVAL_TUNNEL_ALLOWED: [&str; 4] = ["以太网", "Ethernet", "Tailscale", "Loopback"];

/// A driver description that names a userspace tunnel (Wintun / TAP / a product that calls itself a tunnel).
fn looks_like_tunnel(info: &AdapterInfo) -> bool {
    let description = info.description.to_ascii_lowercase();
    description.contains("wintun")
        || description.contains("tap-windows")
        || description.contains("tap-0901")
        || description.contains("tunnel")
}

/// The tunnels that are **not ours** and are up right now (v5.1).
///
/// Why this exists: two Wintun tunnels can be up at once, and the second one wins the default route *and*
/// the port-53 hijack without either product noticing. The check table then printed a clean 9/9 while every
/// name resolved through the other tunnel's fake-ip pool — the `198.18.0.13` field reading. Naming the
/// adapter is the only honest way to say "a second TUN is on"; nothing here touches it.
///
/// `ours` is the tunnel name the running core is expected to create (see `config::tun_device_name`), not the
/// raw config field: under the fork the config still says `Meta` while the adapter is `LocalEgress-TUN`.
pub fn rival_tunnels<'a>(adapters: &'a [AdapterInfo], ours: &str, allowed: &[&str]) -> Vec<&'a AdapterInfo> {
    let ours = ours.trim();
    adapters
        .iter()
        .filter(|info| info.is_up)
        .filter(|info| looks_like_tunnel(info))
        .filter(|info| ours.is_empty() || !info.name.eq_ignore_ascii_case(ours))
        .filter(|info| !allowed.iter().any(|name| info.name.eq_ignore_ascii_case(name.trim())))
        // Tailscale's driver description says "Tunnel" too; it carries its own routes and never hijacks 53.
        .filter(|info| !info.description.to_ascii_lowercase().contains("tailscale"))
        .collect()
}

/// Decode the `SOCKADDR_INET` a route row carries as an IPv4 address.
pub(crate) fn sockaddr_inet_ipv4(address: &SOCKADDR_INET) -> Option<Ipv4Addr> {
    // SAFETY: reading the union's family tag, then the matching member, is the documented access pattern.
    unsafe {
        if address.si_family != AF_INET {
            return None;
        }
        Some(Ipv4Addr::from(ipv4_from_network_order(address.Ipv4.sin_addr.S_un.S_addr)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hotspot_range_is_the_ics_subnet_only() {
        assert!(is_hotspot_ip(Ipv4Addr::new(192, 168, 137, 1)));
        assert!(is_hotspot_ip(Ipv4Addr::new(192, 168, 137, 255)));
        assert!(!is_hotspot_ip(Ipv4Addr::new(192, 168, 1, 1)));
        assert!(!is_hotspot_ip(Ipv4Addr::new(192, 168, 138, 1)));
        assert!(!is_hotspot_ip(Ipv4Addr::new(10, 0, 0, 1)));
    }

    #[test]
    fn adapter_reports_itself_as_hotspot_only_on_that_subnet() {
        let mut adapter = AdapterInfo {
            name: "Local Area Connection* 1".to_string(),
            description: "Microsoft Wi-Fi Direct Virtual Adapter".to_string(),
            guid: "{11111111-2222-3333-4444-555555555555}".to_string(),
            if_index: 17,
            is_up: true,
            is_wireless: true,
            ipv4: Some(Ipv4Addr::new(192, 168, 137, 1)),
            prefix_len: 24,
            gateway: None,
        };
        assert!(adapter.is_hotspot());
        adapter.ipv4 = Some(Ipv4Addr::new(192, 168, 1, 20));
        assert!(!adapter.is_hotspot());
        adapter.ipv4 = None;
        assert!(!adapter.is_hotspot());
    }

    #[test]
    fn only_our_own_tunnel_namesake_counts_as_ours() {
        // The field machine's real leftover: Up, addressed, description "Meta Tunnel" with no "Wintun".
        let meta_tunnel = AdapterInfo {
            name: "Meta".to_string(),
            description: "Meta Tunnel".to_string(),
            guid: "{0AFD3ED9-02C8-0811-124D-1682118B6574}".to_string(),
            if_index: 35,
            is_up: true,
            is_wireless: false,
            ipv4: Some(Ipv4Addr::new(198, 18, 0, 1)),
            prefix_len: 30,
            gateway: None,
        };
        assert!(is_our_tunnel(&meta_tunnel, "Meta"));
        assert!(is_our_tunnel(&meta_tunnel, "  meta "));

        // Older images name the driver explicitly; that spelling must keep working.
        let mut wintun = meta_tunnel.clone();
        wintun.description = "Wintun Userspace Tunnel".to_string();
        assert!(is_our_tunnel(&wintun, "Meta"));

        // Someone else's adapter, whatever its state or description.
        let mut other_name = meta_tunnel.clone();
        other_name.name = "Tailscale".to_string();
        other_name.description = "Tailscale Tunnel".to_string();
        assert!(!is_our_tunnel(&other_name, "Meta"));

        // Our name, but a physical NIC driver: never ours to remove.
        let mut physical = meta_tunnel.clone();
        physical.description = "Realtek Gaming 2.5GbE Family Controller".to_string();
        assert!(!is_our_tunnel(&physical, "Meta"));

        // No configured name: nothing can match.
        assert!(!is_our_tunnel(&meta_tunnel, "   "));
    }

    #[test]
    fn a_tunnel_only_counts_as_fresh_when_it_is_not_the_pre_existing_one() {
        // The 2.2.13 false green: the same adapter index was already there before the spawn, and it was Up
        // with an address, so "adapter up" alone said healthy while the core had failed to create anything.
        assert!(!tun_is_fresh(Some(35), Some(35), true, true), "same index is the leftover, not a new tunnel");
        // A core cannot reuse a Wintun adapter, so a new index is a real create.
        assert!(tun_is_fresh(Some(35), Some(41), true, true));
        // No baseline (a clean machine): any serving adapter is the one this core made.
        assert!(tun_is_fresh(None, Some(41), true, true));
        // Not serving yet.
        assert!(!tun_is_fresh(None, Some(41), false, true));
        assert!(!tun_is_fresh(None, Some(41), true, false));
        // No adapter at all.
        assert!(!tun_is_fresh(None, None, true, true));
        assert!(!tun_is_fresh(Some(35), None, true, true));
    }

    /// v5.1: the field state that made the check table read 9/9 while `claude.ai` answered `198.18.0.13` —
    /// our fork tunnel up on one side, SpeedLinkTun's `Meta` up on the other.
    #[test]
    fn a_second_live_tunnel_is_named_and_ours_and_the_allow_list_are_not() {
        let mk = |name: &str, description: &str, if_index: u32, is_up: bool| AdapterInfo {
            name: name.to_string(),
            description: description.to_string(),
            guid: format!("{{00000000-0000-0000-0000-{if_index:012}}}"),
            if_index,
            is_up,
            is_wireless: false,
            ipv4: Some(Ipv4Addr::new(192, 0, 2, 1)),
            prefix_len: 30,
            gateway: None,
        };
        let adapters = vec![
            mk("LocalEgress-TUN", "Wintun Userspace Tunnel", 53, true),
            mk("Meta", "Meta Tunnel", 32, true),
            mk("Tailscale", "Tailscale Tunnel", 43, true),
            mk("以太网", "Realtek Gaming 2.5GbE Family Controller", 9, true),
            mk("Loopback", "Microsoft KM-TEST Loopback Adapter", 1, true),
            mk("Meta 2", "Meta Tunnel", 60, false),
        ];

        let ours = rival_tunnels(&adapters, "LocalEgress-TUN", &RIVAL_TUNNEL_ALLOWED);
        assert_eq!(ours.len(), 1, "{ours:?}");
        assert_eq!(ours[0].name, "Meta");
        assert_eq!(ours[0].if_index, 32);

        // The fork's own adapter is never a rival, even though its config still names `Meta`.
        let none = rival_tunnels(&adapters[..1], "LocalEgress-TUN", &RIVAL_TUNNEL_ALLOWED);
        assert!(none.is_empty());

        // A physical NIC whose driver description says "tunnel" is still excluded by name, and a down
        // adapter is not "up" no matter what it is.
        let quiet = rival_tunnels(&adapters[3..], "LocalEgress-TUN", &RIVAL_TUNNEL_ALLOWED);
        assert!(quiet.is_empty(), "{quiet:?}");
    }

    #[test]
    fn listing_finds_at_least_the_loopback_adapter() {        let adapters = list().expect("GetAdaptersAddresses succeeds on any Windows box");
        assert!(!adapters.is_empty(), "an adapter list without loopback is not believable");
        assert!(
            adapters.iter().any(|a| a.name.contains("Loopback") || a.description.contains("Loopback")),
            "loopback adapter missing: {:?}",
            adapters.iter().map(|a| a.name.as_str()).collect::<Vec<_>>()
        );
        for adapter in &adapters {
            if let Some(ip) = adapter.ipv4 {
                assert_eq!(ip.octets().len(), 4);
            }
        }
        assert!(find_by_name("   ").expect("empty name").is_none());
        assert!(find_by_name("no-such-adapter-xyz").expect("unknown name").is_none());

        let first = adapters.first().expect("one adapter").clone();
        let by_index_hit = by_index(first.if_index).expect("index lookup").expect("index resolves");
        assert_eq!(by_index_hit.if_index, first.if_index);
        assert_eq!(by_index_hit.name, first.name);
    }
}
