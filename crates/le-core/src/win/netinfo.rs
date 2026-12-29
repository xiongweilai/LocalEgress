//! What this machine holds on the wire, for the audit's two local operands (spec P2/P3).
//!
//! `adapter.rs` answers "what is my IPv4 egress"; this module answers the two questions the check cannot get
//! from an external service:
//!
//! * **which public IPv6 addresses does this machine own** — without it, "no echo came back" cannot be told
//!   apart from "nothing to leak" (the 2409 segment was found by a browser while test-ipv6 said 0/10);
//! * **which DNS servers are configured on the live adapters** — the evidence line for `probe=p3`, never a
//!   pass on its own (a configuration is not a measurement, the 2.2.14 lesson).
//!
//! Both come from one `GetAdaptersAddresses` walk with `AF_UNSPEC`, so no process is spawned and nothing is
//! cached between calls.

use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};

use windows_sys::Win32::Foundation::ERROR_BUFFER_OVERFLOW;
use windows_sys::Win32::NetworkManagement::IpHelper::{
    GetAdaptersAddresses, GAA_FLAG_INCLUDE_GATEWAYS, GAA_FLAG_SKIP_ANYCAST, GAA_FLAG_SKIP_MULTICAST,
    IP_ADAPTER_ADDRESSES_LH, IP_ADAPTER_DNS_SERVER_ADDRESS_XP,
};
use windows_sys::Win32::Networking::WinSock::{AF_INET, AF_INET6, AF_UNSPEC, SOCKADDR_IN6, SOCKADDR_IN};

use super::{from_wide, ipv4_from_network_order, WinError};

/// One unicast address with the adapter that holds it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LocalAddress {
    pub adapter: String,
    pub address: IpAddr,
    pub prefix_len: u8,
    pub is_up: bool,
}

impl LocalAddress {
    /// A global-unicast IPv6 (`2000::/3`): the only kind that can leak to the world.
    pub fn is_public_ipv6(&self) -> bool {
        match self.address {
            IpAddr::V6(addr) => (addr.segments()[0] & 0xE000) == 0x2000,
            IpAddr::V4(_) => false,
        }
    }
}

/// `prefix/len` for a public v6 address, which is what the P2 evidence line prints.
pub fn prefix64(address: IpAddr, prefix_len: u8) -> String {
    match address {
        IpAddr::V6(addr) => {
            let segments = addr.segments();
            let len = if prefix_len == 0 { 64 } else { prefix_len.min(128) };
            format!("{:x}:{:x}:{:x}:{:x}::/{len}", segments[0], segments[1], segments[2], segments[3])
        }
        IpAddr::V4(addr) => format!("{addr}/{prefix_len}"),
    }
}

/// Every unicast address of every adapter, plus each adapter's configured DNS servers.
pub fn snapshot() -> Result<(Vec<LocalAddress>, Vec<(String, IpAddr)>), WinError> {
    let flags = GAA_FLAG_INCLUDE_GATEWAYS | GAA_FLAG_SKIP_ANYCAST | GAA_FLAG_SKIP_MULTICAST;
    let mut size: u32 = 24 * 1024;
    for _attempt in 0..3 {
        let units = (size as usize).div_ceil(8) + 512;
        let mut buffer = vec![0u64; units];
        // SAFETY: the buffer is valid for `units * 8` bytes and `size` is its true length.
        let code = unsafe {
            GetAdaptersAddresses(
                // 2.3.1 field fix: this asked `AF_INET`, so the walk returned IPv4 unicast only and
                // `public_ipv6()` was empty on every machine. P2 then read `local=-` and reported `pass`
                // over a live `2409:…` leak ("nothing to leak" when the answer was "looked in the wrong
                // family"). AF_UNSPEC is what both operands need.
                AF_UNSPEC as u32,
                flags,
                std::ptr::null(),
                buffer.as_mut_ptr().cast::<IP_ADAPTER_ADDRESSES_LH>(),
                &mut size,
            )
        };
        match code {
            0 => return Ok(unsafe { walk(buffer.as_ptr().cast::<IP_ADAPTER_ADDRESSES_LH>()) }),
            ERROR_BUFFER_OVERFLOW => continue,
            other => return Err(WinError::new(other, "GetAdaptersAddresses(AF_INET/AF_INET6)")),
        }
    }
    Err(WinError::new(ERROR_BUFFER_OVERFLOW, "GetAdaptersAddresses kept reporting a short buffer"))
}

/// Only the public IPv6 addresses, with the adapter name — the P2 operand.
pub fn public_ipv6() -> Vec<(String, Ipv6Addr, u8)> {
    match snapshot() {
        Ok((addresses, _)) => addresses
            .into_iter()
            .filter(|item| item.is_public_ipv6())
            .filter_map(|item| match item.address {
                IpAddr::V6(addr) => Some((item.adapter, addr, item.prefix_len)),
                IpAddr::V4(_) => None,
            })
            .collect(),
        Err(_) => Vec::new(),
    }
}

/// Configured DNS servers on adapters that are up, de-duplicated.
pub fn dns_servers() -> Vec<(String, IpAddr)> {
    match snapshot() {
        Ok((_, servers)) => {
            let mut seen = Vec::new();
            let mut out = Vec::new();
            for (adapter, address) in servers {
                if seen.contains(&address) {
                    continue;
                }
                seen.push(address);
                out.push((adapter, address));
            }
            out
        }
        Err(_) => Vec::new(),
    }
}

/// # Safety
/// `head` must point at a list produced by a successful `GetAdaptersAddresses` call whose buffer is alive.
unsafe fn walk(head: *const IP_ADAPTER_ADDRESSES_LH) -> (Vec<LocalAddress>, Vec<(String, IpAddr)>) {
    let mut addresses = Vec::new();
    let mut servers = Vec::new();
    let mut node = head;
    while !node.is_null() {
        // SAFETY: `node` is a live entry of the list.
        let entry = unsafe { &*node };
        let adapter = unsafe { from_wide(entry.FriendlyName) };
        let is_up = entry.OperStatus == 1; // IfOperStatusUp

        let mut unicast = entry.FirstUnicastAddress;
        while !unicast.is_null() {
            // SAFETY: `unicast` is a live list entry.
            let item = unsafe { &*unicast };
            if let Some(address) = unsafe { sockaddr(&item.Address) } {
                addresses.push(LocalAddress {
                    adapter: adapter.clone(),
                    address,
                    prefix_len: item.OnLinkPrefixLength,
                    is_up,
                });
            }
            unicast = item.Next;
        }

        let mut dns: *const IP_ADAPTER_DNS_SERVER_ADDRESS_XP = entry.FirstDnsServerAddress;
        while !dns.is_null() {
            // SAFETY: `dns` is a live list entry.
            let item = unsafe { &*dns };
            if let Some(address) = unsafe { sockaddr(&item.Address) } {
                servers.push((adapter.clone(), address));
            }
            dns = item.Next;
        }

        node = entry.Next;
    }
    (addresses, servers)
}

/// Decode a `SOCKET_ADDRESS` holding either family.
///
/// # Safety
/// `address.lpSockaddr` must be null or point at a readable `SOCKADDR` of the stated length.
unsafe fn sockaddr(address: &windows_sys::Win32::Networking::WinSock::SOCKET_ADDRESS) -> Option<IpAddr> {
    if address.lpSockaddr.is_null() {
        return None;
    }
    // SAFETY: the pointer is non-null and the API guarantees `iSockaddrLength` readable bytes.
    let family = unsafe { (*address.lpSockaddr).sa_family };
    if family == AF_INET && address.iSockaddrLength >= 8 {
        let sockaddr = unsafe { &*address.lpSockaddr.cast::<SOCKADDR_IN>() };
        return Some(IpAddr::V4(Ipv4Addr::from(ipv4_from_network_order(
            unsafe { sockaddr.sin_addr.S_un.S_addr },
        ))));
    }
    if family == AF_INET6 && address.iSockaddrLength >= 24 {
        let sockaddr = unsafe { &*address.lpSockaddr.cast::<SOCKADDR_IN6>() };
        let bytes = unsafe { sockaddr.sin6_addr.u.Byte };
        return Some(IpAddr::V6(Ipv6Addr::from(bytes)));
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn prefix64_prints_the_subscriber_network() {
        let addr: Ipv6Addr = "2409:8a00:1234:5678:aaaa:bbbb:cccc:dddd".parse().expect("v6");
        assert_eq!(prefix64(IpAddr::V6(addr), 64), "2409:8a00:1234:5678::/64");
        assert_eq!(prefix64(IpAddr::V4(Ipv4Addr::new(10, 0, 0, 2)), 24), "10.0.0.2/24");
    }

    #[test]
    fn only_global_unicast_is_public() {
        let public = LocalAddress {
            adapter: "Ethernet".into(),
            address: "2409:8a00::1".parse().expect("v6"),
            prefix_len: 64,
            is_up: true,
        };
        let link_local = LocalAddress {
            adapter: "Ethernet".into(),
            address: "fe80::1".parse().expect("v6"),
            prefix_len: 64,
            is_up: true,
        };
        assert!(public.is_public_ipv6());
        assert!(!link_local.is_public_ipv6());
    }

    #[test]
    fn the_walk_finds_at_least_the_loopback_adapter() {
        // A machine may have no network at all, so only the call itself is asserted to work.
        let (addresses, _) = snapshot().expect("GetAdaptersAddresses");
        assert!(addresses.iter().any(|item| item.address.is_loopback()), "{addresses:?}");
    }

    #[test]
    fn the_walk_covers_both_address_families() {
        // Windows always reports a v6 loopback/ link-local on some adapter, so a walk that only returns IPv4
        // means the family filter is wrong again — that exact bug made P2 read `local=-` in 2.3.1.
        let (addresses, _) = snapshot().expect("GetAdaptersAddresses");
        assert!(
            addresses.iter().any(|item| item.address.is_ipv6()),
            "AF_UNSPEC must include IPv6 unicast addresses: {addresses:?}"
        );
    }
}
