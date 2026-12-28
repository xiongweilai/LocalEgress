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

use super::{from_wide, ipv4_from_network_order, WinError};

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

/// A leftover adapter that is *ours* but not serving: it carries the configured TUN name, its driver
/// description names Wintun, and it is down or has no IPv4 address. Installing the core over one of these
/// is what produces `configure tun interface: Cannot create a file when that file already exists`.
///
/// All three conditions are required on purpose. A physical NIC, a Tailscale or WireGuard adapter, or any
/// adapter with a different name is never called stale, so a cleanup can never touch something that is not
/// this project's own Wintun remnant.
pub fn is_stale_wintun(info: &AdapterInfo, tun_name: &str) -> bool {
    let wanted = tun_name.trim();
    if wanted.is_empty() || !info.name.eq_ignore_ascii_case(wanted) {
        return false;
    }
    if !info.description.to_ascii_lowercase().contains("wintun") {
        return false;
    }
    !(info.is_up && info.ipv4.is_some())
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
    fn only_our_own_down_wintun_namesake_is_stale() {
        let wintun = AdapterInfo {
            name: "Meta".to_string(),
            description: "Wintun Userspace Tunnel".to_string(),
            if_index: 41,
            is_up: false,
            is_wireless: false,
            ipv4: None,
            prefix_len: 0,
            gateway: None,
        };
        // Down and address-less: a leftover that blocks the next create.
        assert!(is_stale_wintun(&wintun, "Meta"));
        assert!(is_stale_wintun(&wintun, "  meta "));

        // Serving normally: not stale, hands off.
        let mut healthy = wintun.clone();
        healthy.is_up = true;
        healthy.ipv4 = Some(Ipv4Addr::new(198, 18, 0, 1));
        assert!(!is_stale_wintun(&healthy, "Meta"));

        // Someone else's adapter, whatever its state.
        let mut other_name = wintun.clone();
        other_name.name = "Tailscale".to_string();
        assert!(!is_stale_wintun(&other_name, "Meta"));

        // Our name, but not a Wintun driver — never ours to remove.
        let mut other_driver = wintun.clone();
        other_driver.description = "Realtek Gaming 2.5GbE Family Controller".to_string();
        assert!(!is_stale_wintun(&other_driver, "Meta"));

        // No configured name: nothing can match.
        assert!(!is_stale_wintun(&wintun, "   "));
    }

    #[test]
    fn listing_finds_at_least_the_loopback_adapter() {
        let adapters = list().expect("GetAdaptersAddresses succeeds on any Windows box");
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
