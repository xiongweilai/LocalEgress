//! Default route through `GetBestRoute2` / `CreateIpForwardEntry2` / `DeleteIpForwardEntry2`.
//!
//! Contract §5 and §9: the takeover adds one `/0` route through the tunnel and removes exactly that route
//! on release. Two rules are enforced *in safe Rust, before any syscall*, so they hold even when the input
//! comes from a config file:
//!
//! 1. Only a `/0` default route may be added. A host route is never ours to add — in particular
//!    `<gateway>/32 -> Meta` is the "poison route" that black-holes the upstream itself.
//! 2. Nothing is ever added through the TUN adapter named `Meta`; the tunnel already owns the default and a
//!    route pointing back into it loops.
//!
//! Removal is gated by [`StateJournal::may_remove_route`]: a route the journal did not record as
//! "possibly added by us, and not present before" is not removed, even if it looks identical.

use std::fmt;
use std::net::Ipv4Addr;

use windows_sys::Win32::Foundation::WIN32_ERROR;
use windows_sys::Win32::NetworkManagement::IpHelper::{
    CreateIpForwardEntry2, DeleteIpForwardEntry2, FreeMibTable, GetBestRoute2, GetIpForwardTable2,
    InitializeIpForwardEntry, MIB_IPFORWARD_ROW2, MIB_IPFORWARD_TABLE2,
};
use windows_sys::Win32::Networking::WinSock::{AF_INET, SOCKADDR_INET};

use super::adapter::sockaddr_inet_ipv4;
use super::{WinError};
use crate::journal::StateJournal;

/// `ERROR_SUCCESS`.
const NO_ERROR: WIN32_ERROR = 0;
/// `ERROR_ALREADY_EXISTS` — the route is already in the table, which satisfies "may be added".
const ERROR_ALREADY_EXISTS: WIN32_ERROR = 183;
/// `ERROR_FILE_NOT_FOUND` — nothing to delete.
const ERROR_FILE_NOT_FOUND: WIN32_ERROR = 2;
/// `MIB_IPPROTO_NETMGMT`: this route is ours, not learned from DHCP or RA.
const PROTO_NETMGMT: i32 = 3;
/// The TUN adapter name the tunnel brings up; routes into it are never created by us.
pub const TUN_ADAPTER_NAME: &str = "Meta";

/// The current default route: interface index plus next hop.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DefaultRoute {
    pub interface_index: u32,
    pub gateway: Ipv4Addr,
    pub prefix_len: u8,
}

/// Why a route operation was refused without touching the table.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RouteRefusal {
    /// Only `/0` may be added; `prefix_len` was something else.
    PrefixNotDefault(u8),
    /// The target adapter is the tunnel itself.
    PoisonInterface(String),
    /// The journal does not record this route as possibly added by the lease.
    NotOwned { gateway: String },
}

impl fmt::Display for RouteRefusal {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::PrefixNotDefault(prefix) => {
                write!(f, "refusing to add a /{prefix} route: only a /0 default route may be added")
            }
            Self::PoisonInterface(name) => {
                write!(f, "refusing to route through the tunnel adapter {name:?}: that loops")
            }
            Self::NotOwned { gateway } => write!(
                f,
                "refusing to delete the route via {gateway}: the journal does not list it as added by this lease"
            ),
        }
    }
}

/// A refused operation or a Win32 failure.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RouteError {
    Refused(RouteRefusal),
    Win(WinError),
}

impl fmt::Display for RouteError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Refused(refusal) => refusal.fmt(f),
            Self::Win(err) => err.fmt(f),
        }
    }
}

impl std::error::Error for RouteError {}

impl From<WinError> for RouteError {
    fn from(err: WinError) -> Self {
        Self::Win(err)
    }
}

impl From<RouteRefusal> for RouteError {
    fn from(refusal: RouteRefusal) -> Self {
        Self::Refused(refusal)
    }
}

/// The pure gate for "may this route be added at all".
pub fn check_add(prefix_len: u8, adapter_name: &str) -> Result<(), RouteRefusal> {
    if prefix_len != 0 {
        return Err(RouteRefusal::PrefixNotDefault(prefix_len));
    }
    if adapter_name.trim().eq_ignore_ascii_case(TUN_ADAPTER_NAME) {
        return Err(RouteRefusal::PoisonInterface(adapter_name.trim().to_string()));
    }
    Ok(())
}

/// The pure gate for "may this route be removed", delegated to the journal.
pub fn check_remove(journal: &StateJournal, gateway: &str) -> Result<(), RouteRefusal> {
    if journal.may_remove_route(gateway) {
        Ok(())
    } else {
        Err(RouteRefusal::NotOwned { gateway: gateway.to_string() })
    }
}

fn sockaddr(ip: Ipv4Addr) -> SOCKADDR_INET {
    let mut address = SOCKADDR_INET::default();
    // Writing a union member is safe in Rust; only reading one needs `unsafe`, which
    // `sockaddr_inet_ipv4` handles.
    address.si_family = AF_INET;
    address.Ipv4.sin_family = AF_INET;
    address.Ipv4.sin_addr.S_un.S_addr = u32::from_ne_bytes(ip.octets());
    address
}

/// `GetBestRoute2` for `0.0.0.0/0`: the route Windows would use for the internet.
///
/// This is the *longest-prefix-match* answer, not a lookup of a literal `0.0.0.0/0` row. Behind a TUN
/// adapter the returned row is typically the covering prefix the tunnel installs (e.g. `198.18.0.0/15`
/// on `Meta`), and `confirm`/`restore` code must treat it as "where traffic actually goes", never as
/// proof that the system table contains a `/0` entry.
pub fn default_route() -> Result<Option<DefaultRoute>, RouteError> {
    let destination = sockaddr(Ipv4Addr::UNSPECIFIED);
    let mut row = MIB_IPFORWARD_ROW2::default();
    let mut source = SOCKADDR_INET::default();
    // SAFETY: all out-pointers are valid for the duration of the call; a null interface/source means
    // "unspecified", which is what asks for the best route to the destination.
    let code = unsafe {
        GetBestRoute2(
            std::ptr::null(),
            0,
            std::ptr::null(),
            &destination,
            0,
            &mut row,
            &mut source,
        )
    };
    if code != NO_ERROR {
        return Err(RouteError::Win(WinError::new(code, "GetBestRoute2(0.0.0.0/0)")));
    }
    if row.InterfaceIndex == 0 {
        return Ok(None);
    }
    let gateway = sockaddr_inet_ipv4(&row.NextHop).unwrap_or(Ipv4Addr::UNSPECIFIED);
    Ok(Some(DefaultRoute {
        interface_index: row.InterfaceIndex,
        gateway,
        prefix_len: row.DestinationPrefix.PrefixLength,
    }))
}

/// Public destinations used to ask Windows where traffic would actually leave right now.
///
/// These are stable public resolver addresses, not machine-specific values: the question is "which interface
/// does the forwarding table pick for ordinary internet traffic", and a literal public address answers it
/// through the same longest-prefix-match path an application uses. Both probes must agree before the evidence
/// chain calls the route ours.
pub const PUBLIC_EGRESS_PROBES: [Ipv4Addr; 2] =
    [Ipv4Addr::new(1, 1, 1, 1), Ipv4Addr::new(8, 8, 8, 8)];

/// The real longest-prefix-match route to one public destination, as opposed to the literal `/0` row.
pub fn best_route_to(destination: Ipv4Addr) -> Result<Option<DefaultRoute>, RouteError> {
    let target = sockaddr(destination);
    let mut row = MIB_IPFORWARD_ROW2::default();
    let mut source = SOCKADDR_INET::default();
    // SAFETY: all out-pointers are valid for the duration of the call; a null interface/source means
    // "unspecified", which is what asks for the best route to the destination.
    let code = unsafe {
        GetBestRoute2(
            std::ptr::null(),
            0,
            std::ptr::null(),
            &target,
            0,
            &mut row,
            &mut source,
        )
    };
    if code != NO_ERROR {
        return Err(RouteError::Win(WinError::new(
            code,
            format!("GetBestRoute2({destination})"),
        )));
    }
    if row.InterfaceIndex == 0 {
        return Ok(None);
    }
    let gateway = sockaddr_inet_ipv4(&row.NextHop).unwrap_or(Ipv4Addr::UNSPECIFIED);
    Ok(Some(DefaultRoute {
        interface_index: row.InterfaceIndex,
        gateway,
        prefix_len: row.DestinationPrefix.PrefixLength,
    }))
}

/// One probe answer: the public destination and the route Windows actually chooses for it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PublicEgressProbe {
    pub destination: Ipv4Addr,
    pub route: DefaultRoute,
}

/// Ask Windows what route each public probe takes. Unlike [`internet_routes`], this is the real
/// longest-prefix-match answer: a core that installs split routes (`0.0.0.0/5`, `8.0.0.0/7`, …) is visible
/// here even though it leaves no literal `0.0.0.0/0` row on its adapter.
pub fn public_egress_probes() -> Result<Vec<PublicEgressProbe>, RouteError> {
    let mut out = Vec::with_capacity(PUBLIC_EGRESS_PROBES.len());
    for destination in PUBLIC_EGRESS_PROBES {
        let Some(route) = best_route_to(destination)? else {
            return Ok(Vec::new());
        };
        out.push(PublicEgressProbe { destination, route });
    }
    Ok(out)
}

/// The first probe only when every public probe chose the same interface. A split answer is not proof
/// that our tunnel carries internet traffic, so the evidence chain must treat it as "not our tunnel".
pub fn unanimous_public_route(probes: &[PublicEgressProbe]) -> Option<&PublicEgressProbe> {
    let first = probes.first()?;
    probes
        .iter()
        .all(|probe| probe.route.interface_index == first.route.interface_index)
        .then_some(first)
}

/// One forwarding-table row that could carry internet traffic, as far as the renderer is concerned.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InternetRoute {
    pub interface_index: u32,
    pub gateway: Ipv4Addr,
    /// 0 for `0.0.0.0/0`, 1 for the `0.0.0.0/1` + `128.0.0.0/1` pair a TUN installs.
    pub prefix_len: u8,
    pub metric: u32,
}

/// Every IPv4 row whose destination covers the whole internet (`/0` and the two `/1`s), with a real next
/// hop.
///
/// This is what `Renderer.OutboundViaRouteTable` reads through `Get-NetRoute`: with `auto-route` on, the
/// tunnel owns the more specific `/1` rows and `GetBestRoute2` would answer "Meta", which is exactly the
/// interface that must *not* be pinned. Walking the table is the only way to see the physical adapter's
/// `/0` row that is still there underneath.
pub fn internet_routes() -> Result<Vec<InternetRoute>, RouteError> {
    let mut table: *mut MIB_IPFORWARD_TABLE2 = std::ptr::null_mut();
    // SAFETY: `table` is an out-pointer that the API either fills or leaves null.
    let code = unsafe { GetIpForwardTable2(AF_INET, &mut table) };
    if code != NO_ERROR || table.is_null() {
        return Err(RouteError::Win(WinError::new(code, "GetIpForwardTable2(AF_INET)")));
    }
    let mut out: Vec<InternetRoute> = Vec::new();
    {
        // SAFETY: `table` is a live table from the call above; every read stays inside `NumEntries`.
        let count = unsafe { (*table).NumEntries } as usize;
        let offset = std::mem::offset_of!(MIB_IPFORWARD_TABLE2, Table);
        let stride = std::mem::size_of::<MIB_IPFORWARD_ROW2>();
        for index in 0..count {
            // SAFETY: `index < NumEntries`, so the row lies inside the allocation.
            let row = unsafe { &*(table.cast::<u8>().add(offset + index * stride).cast::<MIB_IPFORWARD_ROW2>()) };
            let prefix_len = row.DestinationPrefix.PrefixLength;
            if prefix_len > 1 {
                continue;
            }
            let Some(gateway) = sockaddr_inet_ipv4(&row.NextHop) else { continue };
            // A next hop of 0.0.0.0 is an on-link route: it says nothing about where egress leaves.
            if gateway.is_unspecified() || row.InterfaceIndex == 0 {
                continue;
            }
            out.push(InternetRoute {
                interface_index: row.InterfaceIndex,
                gateway,
                prefix_len,
                metric: row.Metric,
            });
        }
    }
    // SAFETY: the table came from GetIpForwardTable2 and is freed exactly once.
    unsafe { FreeMibTable(table.cast()) };

    // Most specific first, then lowest metric: the order Windows itself would prefer among these rows.
    out.sort_by(|a, b| {
        b.prefix_len
            .cmp(&a.prefix_len)
            .then(a.metric.cmp(&b.metric))
            .then(a.interface_index.cmp(&b.interface_index))
    });
    Ok(out)
}

/// Adapter aliases that never carry real egress traffic, matched case-insensitively against the name and
/// the description. The same list `Renderer.VirtualAdapterPattern` uses, so a Hyper-V switch or a WSL
/// adapter cannot be pinned as the outbound interface.
pub const VIRTUAL_ADAPTER_PATTERNS: [&str; 12] = [
    "vEthernet",
    "Hyper-V",
    "VMware",
    "VirtualBox",
    "WSL",
    "Docker",
    "TAP-",
    "Wintun",
    "Wi-Fi Direct",
    "Wireless Direct",
    "Local Area Connection",
    "Npcap",
];

/// Is this adapter something other than the physical egress interface?
pub fn is_virtual_adapter(name: &str, description: &str) -> bool {
    let name_lower = name.to_ascii_lowercase();
    let description_lower = description.to_ascii_lowercase();
    VIRTUAL_ADAPTER_PATTERNS.iter().any(|pattern| {
        let pattern = pattern.to_ascii_lowercase();
        name_lower.contains(&pattern) || description_lower.contains(&pattern)
    }) || name_lower.contains("loopback")
}

/// The first candidate whose adapter is up and physical, skipping the tunnel by name and by index.
///
/// Pure: the caller supplies the candidates and the adapter lookup, so the choice can be tested without a
/// route table.
pub fn pick_egress(
    candidates: &[InternetRoute],
    tun_name: &str,
    adapter_of: impl Fn(u32) -> Option<super::adapter::AdapterInfo>,
) -> Option<InternetRoute> {
    for candidate in candidates {
        let Some(adapter) = adapter_of(candidate.interface_index) else { continue };
        if !adapter.is_up {
            continue;
        }
        if adapter.name.trim().eq_ignore_ascii_case(tun_name.trim()) {
            continue;
        }
        if is_virtual_adapter(&adapter.name, &adapter.description) {
            continue;
        }
        return Some(candidate.clone());
    }
    None
}

/// Add `0.0.0.0/0` via `gateway` on `if_index`, after the pure gates in [`check_add`].
///
/// An existing identical route counts as success (`ERROR_ALREADY_EXISTS`): the table already says what we
/// wanted it to say.
pub fn add_default(gateway: Ipv4Addr, if_index: u32, adapter_name: &str) -> Result<(), RouteError> {
    check_add(0, adapter_name)?;
    if if_index == 0 {
        return Err(RouteError::Win(WinError::new(0, "add_default needs a non-zero interface index")));
    }

    let mut row = MIB_IPFORWARD_ROW2::default();
    // SAFETY: `row` is a valid, writable, zeroed struct.
    unsafe { InitializeIpForwardEntry(&mut row) };
    row.InterfaceIndex = if_index;
    row.DestinationPrefix.PrefixLength = 0;
    row.DestinationPrefix.Prefix = sockaddr(Ipv4Addr::UNSPECIFIED);
    row.NextHop = sockaddr(gateway);
    row.Metric = 1;
    row.Protocol = PROTO_NETMGMT;

    // SAFETY: `row` is fully initialised and valid for the duration of the call.
    let code = unsafe { CreateIpForwardEntry2(&row) };
    match code {
        NO_ERROR | ERROR_ALREADY_EXISTS => Ok(()),
        other => Err(RouteError::Win(WinError::new(
            other,
            format!("CreateIpForwardEntry2(0.0.0.0/0 via {gateway} if {if_index})"),
        ))),
    }
}

/// Remove the default route the journal owns.
///
/// Returns `Ok(true)` when a row was deleted, `Ok(false)` when the table no longer had it.
pub fn delete_default(journal: &StateJournal) -> Result<bool, RouteError> {
    let gateway_text = journal.gateway.trim();
    check_remove(journal, gateway_text)?;
    let gateway: Ipv4Addr = gateway_text.parse().map_err(|_| {
        RouteError::Win(WinError::new(
            0,
            format!("journal gateway {gateway_text:?} is not an IPv4 address"),
        ))
    })?;

    let mut table: *mut MIB_IPFORWARD_TABLE2 = std::ptr::null_mut();
    // SAFETY: `table` is an out-pointer that the API either fills or leaves null.
    let code = unsafe { GetIpForwardTable2(AF_INET, &mut table) };
    if code != NO_ERROR || table.is_null() {
        return Err(RouteError::Win(WinError::new(code, "GetIpForwardTable2(AF_INET)")));
    }

    let entries = {
        // SAFETY: `table` is a live table from the call above.
        let count = unsafe { (*table).NumEntries } as usize;
        let offset = std::mem::offset_of!(MIB_IPFORWARD_TABLE2, Table);
        let stride = std::mem::size_of::<MIB_IPFORWARD_ROW2>();
        let mut found: Option<usize> = None;
        for index in 0..count {
            // SAFETY: `index < NumEntries`, so the row lies inside the allocation.
            let row = unsafe { &*(table.cast::<u8>().add(offset + index * stride).cast::<MIB_IPFORWARD_ROW2>()) };
            let same_gateway = sockaddr_inet_ipv4(&row.NextHop) == Some(gateway);
            if row.DestinationPrefix.PrefixLength == 0 && same_gateway {
                found = Some(index);
                break;
            }
        }
        found
    };
    let row_bytes = entries.map(|index| {
        let offset = std::mem::offset_of!(MIB_IPFORWARD_TABLE2, Table);
        let stride = std::mem::size_of::<MIB_IPFORWARD_ROW2>();
        // SAFETY: `index < NumEntries`; the copy is a plain struct copy.
        unsafe { *table.cast::<u8>().add(offset + index * stride).cast::<MIB_IPFORWARD_ROW2>() }
    });
    // SAFETY: the table came from GetIpForwardTable2 and is freed exactly once.
    unsafe { FreeMibTable(table.cast()) };

    let Some(row) = row_bytes else {
        return Ok(false);
    };
    // SAFETY: `row` is a copy of a table entry, valid for the duration of the call.
    let code = unsafe { DeleteIpForwardEntry2(&row) };
    match code {
        NO_ERROR => Ok(true),
        ERROR_FILE_NOT_FOUND => Ok(false),
        other => Err(RouteError::Win(WinError::new(
            other,
            format!("DeleteIpForwardEntry2(0.0.0.0/0 via {gateway})"),
        ))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn owned_journal(gateway: &str) -> StateJournal {
        StateJournal {
            gateway: gateway.to_string(),
            route_may_have_been_added: true,
            route_was_present: false,
            ..Default::default()
        }
    }

    #[test]
    fn the_gateway_host_route_via_meta_is_refused() {
        // The poison route: a /32 to the gateway pointing back into the tunnel.
        let refusal = check_add(32, TUN_ADAPTER_NAME).expect_err("must refuse");
        assert_eq!(refusal, RouteRefusal::PrefixNotDefault(32));
        let text = refusal.to_string();
        assert!(text.contains("/32"), "{text}");

        // Even a /0 through Meta would loop, so the interface is checked independently.
        let refusal = check_add(0, "meta").expect_err("case-insensitive");
        assert_eq!(refusal, RouteRefusal::PoisonInterface("meta".to_string()));
        assert!(
            refusal.to_string().to_lowercase().contains("meta"),
            "the message names the adapter: {refusal}"
        );
        assert!(check_add(0, "  Meta  ").is_err());
    }

    #[test]
    fn only_a_zero_prefix_on_a_real_adapter_passes() {
        assert_eq!(check_add(0, "Ethernet"), Ok(()));
        assert_eq!(check_add(0, "Ethernet 2"), Ok(()));
        assert_eq!(check_add(1, "Ethernet"), Err(RouteRefusal::PrefixNotDefault(1)));
        assert_eq!(check_add(24, "Wi-Fi"), Err(RouteRefusal::PrefixNotDefault(24)));
    }

    #[test]
    fn a_route_the_journal_did_not_add_is_never_deleted() {
        // Present before the lease took over: not ours.
        let mut journal = owned_journal("10.20.30.1");
        journal.route_was_present = true;
        let err = delete_default(&journal).expect_err("must refuse");
        assert_eq!(
            err,
            RouteError::Refused(RouteRefusal::NotOwned { gateway: "10.20.30.1".to_string() })
        );

        // Never marked as possibly added: not ours either.
        let mut journal = owned_journal("10.20.30.1");
        journal.route_may_have_been_added = false;
        assert!(matches!(delete_default(&journal), Err(RouteError::Refused(_))));

        // Empty journal: nothing to delete, and no syscall is attempted.
        assert!(matches!(delete_default(&StateJournal::default()), Err(RouteError::Refused(_))));
    }

    #[test]
    fn a_gateway_recorded_as_ours_is_accepted_by_the_gate() {
        let journal = owned_journal("192.168.137.1");
        assert_eq!(check_remove(&journal, "192.168.137.1"), Ok(()));
        assert!(check_remove(&journal, "192.168.137.254").is_err(), "a different gateway is not ours");
    }

    #[test]
    fn the_current_default_route_is_readable() {
        // Read-only: GetBestRoute2 changes nothing. On a machine with no default route this is None.
        let route = default_route().expect("GetBestRoute2 succeeds");
        if let Some(route) = route {
            assert_ne!(route.interface_index, 0);
            assert!(route.prefix_len <= 32);
        }
    }

    fn candidate(interface_index: u32, gateway: &str, prefix_len: u8, metric: u32) -> InternetRoute {
        InternetRoute {
            interface_index,
            gateway: gateway.parse().expect("gateway"),
            prefix_len,
            metric,
        }
    }

    fn adapter(index: u32, name: &str, description: &str) -> super::super::adapter::AdapterInfo {
        super::super::adapter::AdapterInfo {
            name: name.to_string(),
            description: description.to_string(),
            guid: format!("{{{index:08X}-0000-0000-0000-000000000000}}"),
            if_index: index,
            is_up: true,
            is_wireless: false,
            ipv4: Some(std::net::Ipv4Addr::new(192, 168, 1, 20)),
            prefix_len: 24,
            gateway: Some(std::net::Ipv4Addr::new(192, 168, 1, 1)),
        }
    }

    #[test]
    fn the_tunnel_row_never_becomes_the_pinned_interface() {
        // The shape the tunnel leaves behind: it owns the two /1 rows, the physical NIC still has /0.
        let routes = vec![
            candidate(27, "198.18.0.2", 1, 5),
            candidate(12, "192.168.77.1", 0, 25),
        ];
        let adapters = |index: u32| match index {
            27 => Some(adapter(27, "Meta", "Mihomo")),
            12 => Some(adapter(12, "Ethernet", "Realtek PCIe GbE Family Controller")),
            _ => None,
        };
        let picked = pick_egress(&routes, "Meta", adapters).expect("the physical NIC must win");
        assert_eq!(picked.interface_index, 12);
        assert_eq!(picked.gateway, std::net::Ipv4Addr::new(192, 168, 77, 1));
    }

    #[test]
    fn virtual_adapters_are_skipped_and_nothing_is_pinned_when_only_they_are_left() {
        let routes = vec![candidate(20, "192.168.137.1", 0, 10), candidate(12, "192.168.77.1", 0, 30)];
        let adapters = |index: u32| match index {
            20 => Some(adapter(20, "vEthernet (WSL)", "Hyper-V Virtual Ethernet Adapter")),
            12 => Some(adapter(12, "Ethernet", "Realtek PCIe GbE Family Controller")),
            _ => None,
        };
        assert_eq!(pick_egress(&routes, "Meta", adapters).map(|r| r.interface_index), Some(12));

        let only_virtual = |index: u32| match index {
            20 => Some(adapter(20, "vEthernet (WSL)", "Hyper-V Virtual Ethernet Adapter")),
            _ => None,
        };
        assert!(pick_egress(&routes, "Meta", only_virtual).is_none(), "a Hyper-V switch is not egress");
    }

    #[test]
    fn a_down_adapter_is_not_egress() {
        let routes = vec![candidate(12, "192.168.77.1", 0, 25)];
        let down = |index: u32| match index {
            12 => {
                let mut item = adapter(12, "Ethernet", "Realtek");
                item.is_up = false;
                Some(item)
            }
            _ => None,
        };
        assert!(pick_egress(&routes, "Meta", down).is_none());
    }

    #[test]
    fn the_virtual_adapter_patterns_match_the_shipped_list() {
        for (name, description) in [
            ("vEthernet (Default Switch)", "Hyper-V Virtual Ethernet Adapter"),
            ("VMware Network Adapter VMnet8", "VMware"),
            ("Local Area Connection* 10", "Microsoft Wi-Fi Direct Virtual Adapter"),
            ("Loopback Pseudo-Interface 1", "Microsoft Loopback Adapter"),
            ("wg0", "Wintun Userspace Tunnel"),
        ] {
            assert!(is_virtual_adapter(name, description), "{name} should not be pinned");
        }
        assert!(!is_virtual_adapter("Ethernet", "Realtek PCIe GbE Family Controller"));
        assert!(!is_virtual_adapter("WLAN", "Intel(R) Wi-Fi 6 AX201 160MHz"));
        // The tunnel is excluded by its configured name, not by a pattern: a user may call it anything.
        assert!(!is_virtual_adapter("Meta", "Mihomo"));
    }

    #[test]
    fn public_egress_probes_read_the_longest_prefix_match_not_only_the_default_row() {
        // Read-only. The probe list is public and generic; whether the machine currently has a route is
        // environment-dependent, but any returned row must be a plausible best route.
        let probes = public_egress_probes().expect("GetBestRoute2 succeeds");
        if !probes.is_empty() {
            assert_eq!(probes.len(), PUBLIC_EGRESS_PROBES.len());
            for probe in &probes {
                assert_ne!(probe.route.interface_index, 0);
                assert!(probe.route.prefix_len <= 32);
            }
        }
        let row = |if_index: u32, prefix_len: u8, gateway: &str| PublicEgressProbe {
            destination: Ipv4Addr::new(1, 1, 1, 1),
            route: DefaultRoute {
                interface_index: if_index,
                gateway: gateway.parse().expect("gateway"),
                prefix_len,
            },
        };
        let both_same = vec![row(54, 5, "0.0.0.0"), row(54, 5, "0.0.0.0")];
        assert_eq!(
            unanimous_public_route(&both_same).map(|probe| probe.route.interface_index),
            Some(54)
        );
        let split = vec![row(54, 5, "0.0.0.0"), row(9, 0, "192.0.2.1")];
        assert!(unanimous_public_route(&split).is_none(), "split public routes are not our tunnel");
        assert!(unanimous_public_route(&[]).is_none());
    }

    #[test]
    fn the_internet_route_table_is_readable() {
        // Read-only. Every row the walk returns must be a shape the picker understands.
        let routes = internet_routes().expect("GetIpForwardTable2 succeeds");
        for route in &routes {
            assert!(route.prefix_len <= 1);
            assert!(!route.gateway.is_unspecified(), "on-link rows are filtered out");
        }
        assert!(
            routes.windows(2).all(|pair| (pair[0].prefix_len, pair[0].metric)
                <= (pair[1].prefix_len, pair[1].metric)),
            "rows are sorted most-specific-first, then by metric"
        );
    }
}
