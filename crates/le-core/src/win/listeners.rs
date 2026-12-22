//! TCP listeners through `GetExtendedTcpTable(TCP_TABLE_OWNER_PID_LISTENER)`.
//!
//! The shipped build ran `Get-NetTCPConnection -State Listen` and parsed its output. This is the same data
//! without a PowerShell host: one table read for IPv4, one for IPv6, and the owning pid resolved to an
//! image name by [`super::process`].
//!
//! Ordering is part of the contract (§3, `conflicts`): the three ports this project owns come first —
//! `11808` upstream, `9090` mihomo controller, `8899` hotspot proxy — then everything else by port.

use std::net::{Ipv4Addr, Ipv6Addr};

use windows_sys::Win32::NetworkManagement::IpHelper::{
    GetExtendedTcpTable, MIB_TCP6ROW_OWNER_PID, MIB_TCP6TABLE_OWNER_PID, MIB_TCPROW_OWNER_PID,
    MIB_TCPTABLE_OWNER_PID, TCP_TABLE_OWNER_PID_LISTENER,
};
use windows_sys::Win32::Networking::WinSock::AF_INET6;

use super::{ipv4_from_network_order, process, WinError};

/// `AF_INET` as the `GetExtendedTcpTable` family argument (`ADDRESS_FAMILY`).
const FAMILY_INET: u32 = 2;
/// `ERROR_INSUFFICIENT_BUFFER`.
const ERROR_INSUFFICIENT_BUFFER: u32 = 122;

/// Ports this project cares about, in display order.
pub const PINNED_PORTS: [u16; 3] = [11808, 9090, 8899];

/// One listening socket.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TcpListenerInfo {
    /// `127.0.0.1` / `0.0.0.0` / `::1` / `fe80::1%12` — IPv6 scope ids are kept because they matter.
    pub address: String,
    pub port: u16,
    pub pid: u32,
    /// Image name such as `mihomo.exe`, `None` when the pid vanished or is not readable.
    pub process: Option<String>,
}

impl TcpListenerInfo {
    /// Whether this socket is bound to every IPv4 interface — the shape the contract forbids for the
    /// controller and the hotspot proxy.
    pub fn is_wildcard(&self) -> bool {
        self.address == "0.0.0.0" || self.address == "::"
    }

    fn sort_key_with(&self, pinned: &[u16]) -> (u8, u16, &str) {
        let rank = pinned
            .iter()
            .position(|port| *port == self.port)
            .map_or(u8::MAX, |index| index as u8);
        (rank, self.port, self.address.as_str())
    }
}

/// Order in place against a caller-supplied pin list: pinned ports first (in the order given), then by port,
/// then by address.
///
/// The pin list is a parameter because the upstream port is configuration, not a constant: a user who moves
/// the local proxy to another port must see *that* port pinned at the top, not `11808`.
pub fn sort_listeners_with(items: &mut [TcpListenerInfo], pinned: &[u16]) {
    items.sort_by(|a, b| a.sort_key_with(pinned).cmp(&b.sort_key_with(pinned)));
}

/// Order in place with the contract's default pins (`11808`, `9090`, `8899`).
pub fn sort_listeners(items: &mut [TcpListenerInfo]) {
    sort_listeners_with(items, &PINNED_PORTS);
}

/// Every IPv4 and IPv6 listening socket, ordered as [`sort_listeners`] describes.
pub fn list_tcp_listeners() -> Result<Vec<TcpListenerInfo>, WinError> {
    let mut items = Vec::new();
    items.extend(ipv4_listeners()?);
    items.extend(ipv6_listeners()?);
    sort_listeners(&mut items);
    Ok(items)
}

/// Listening ports only, ordered — the shape a caller compares against `11808`/`9090`/`8899`.
pub fn listening_ports() -> Result<Vec<u16>, WinError> {
    let mut ports: Vec<u16> = list_tcp_listeners()?.into_iter().map(|item| item.port).collect();
    ports.dedup();
    Ok(ports)
}

/// `dwLocalPort` carries the port big-endian in its low two bytes.
fn decode_port(raw: u32) -> u16 {
    u16::from_be_bytes([(raw & 0xFF) as u8, ((raw >> 8) & 0xFF) as u8])
}

fn table_bytes(family: u32, size: u32) -> Result<Vec<u8>, WinError> {
    let mut buffer = vec![0u8; size as usize];
    let mut written = size;
    // SAFETY: the buffer is valid for `written` bytes and `written` holds its true capacity.
    let code = unsafe {
        GetExtendedTcpTable(
            buffer.as_mut_ptr().cast(),
            &mut written,
            0,
            family,
            TCP_TABLE_OWNER_PID_LISTENER,
            0,
        )
    };
    if code != 0 {
        return Err(WinError::new(code, "GetExtendedTcpTable(TCP_TABLE_OWNER_PID_LISTENER)"));
    }
    buffer.truncate(written as usize);
    Ok(buffer)
}

/// First call with a null buffer reports the required size; then one real call.
fn fetch_table(family: u32) -> Result<Vec<u8>, WinError> {
    let mut size: u32 = 0;
    // SAFETY: a null buffer with size 0 is the documented size query.
    let code = unsafe {
        GetExtendedTcpTable(
            std::ptr::null_mut(),
            &mut size,
            0,
            family,
            TCP_TABLE_OWNER_PID_LISTENER,
            0,
        )
    };
    if code == 0 && size == 0 {
        return Ok(Vec::new());
    }
    if code != ERROR_INSUFFICIENT_BUFFER {
        return Err(WinError::new(code, "GetExtendedTcpTable size query"));
    }
    // Some builds need a second profile pass to settle on the exact size.
    for _attempt in 0..3 {
        match table_bytes(family, size) {
            Ok(bytes) => return Ok(bytes),
            Err(err) if err.code() == ERROR_INSUFFICIENT_BUFFER => {
                size = size.saturating_mul(2).saturating_add(4096);
            }
            Err(err) => return Err(err),
        }
    }
    Err(WinError::new(ERROR_INSUFFICIENT_BUFFER, "GetExtendedTcpTable kept reporting a short buffer"))
}

fn ipv4_listeners() -> Result<Vec<TcpListenerInfo>, WinError> {
    let bytes = fetch_table(FAMILY_INET)?;
    if bytes.len() < std::mem::size_of::<u32>() {
        return Ok(Vec::new());
    }
    // SAFETY: the buffer starts with the `dwNumEntries` field of the table struct.
    let count = unsafe { *bytes.as_ptr().cast::<u32>() } as usize;
    let offset = std::mem::offset_of!(MIB_TCPTABLE_OWNER_PID, table);
    let stride = std::mem::size_of::<MIB_TCPROW_OWNER_PID>();
    if offset + count * stride > bytes.len() {
        return Err(WinError::new(
            0,
            format!(
                "GetExtendedTcpTable returned {count} IPv4 rows but only {} bytes",
                bytes.len()
            ),
        ));
    }
    let mut out = Vec::with_capacity(count);
    for index in 0..count {
        // SAFETY: the bounds check above proves this row lies inside the buffer.
        let row = unsafe { &*bytes.as_ptr().add(offset + index * stride).cast::<MIB_TCPROW_OWNER_PID>() };
        out.push(TcpListenerInfo {
            address: Ipv4Addr::from(ipv4_from_network_order(row.dwLocalAddr)).to_string(),
            port: decode_port(row.dwLocalPort),
            pid: row.dwOwningPid,
            process: process::process_name(row.dwOwningPid),
        });
    }
    Ok(out)
}

fn ipv6_listeners() -> Result<Vec<TcpListenerInfo>, WinError> {
    let bytes = fetch_table(u32::from(AF_INET6))?;
    if bytes.len() < std::mem::size_of::<u32>() {
        return Ok(Vec::new());
    }
    // SAFETY: as above, the table starts with its entry count.
    let count = unsafe { *bytes.as_ptr().cast::<u32>() } as usize;
    let offset = std::mem::offset_of!(MIB_TCP6TABLE_OWNER_PID, table);
    let stride = std::mem::size_of::<MIB_TCP6ROW_OWNER_PID>();
    if offset + count * stride > bytes.len() {
        return Err(WinError::new(
            0,
            format!(
                "GetExtendedTcpTable returned {count} IPv6 rows but only {} bytes",
                bytes.len()
            ),
        ));
    }
    let mut out = Vec::with_capacity(count);
    for index in 0..count {
        // SAFETY: the bounds check above proves this row lies inside the buffer.
        let row = unsafe { &*bytes.as_ptr().add(offset + index * stride).cast::<MIB_TCP6ROW_OWNER_PID>() };
        let address = Ipv6Addr::from(row.ucLocalAddr);
        let text = if row.dwLocalScopeId == 0 {
            address.to_string()
        } else {
            format!("{address}%{}", row.dwLocalScopeId)
        };
        out.push(TcpListenerInfo {
            address: text,
            port: decode_port(row.dwLocalPort),
            pid: row.dwOwningPid,
            process: process::process_name(row.dwOwningPid),
        });
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn item(address: &str, port: u16, pid: u32) -> TcpListenerInfo {
        TcpListenerInfo {
            address: address.to_string(),
            port,
            pid,
            process: None,
        }
    }

    #[test]
    fn ports_decode_from_network_order() {
        // The API stores the port in network byte order inside a DWORD. Port 80 is the textbook case:
        // wire bytes [0x00, 0x50] read back as the DWORD 0x0000_5000.
        assert_eq!(decode_port(0x0000_5000), 80);
        // 9090 = 0x2382 on the wire -> DWORD 0x0000_8223.
        assert_eq!(decode_port(0x0000_8223), 9090);
        // 11808 = 0x2E20 on the wire -> DWORD 0x0000_202E.
        assert_eq!(decode_port(0x0000_202E), 11808);
        // 8899 = 0x22C3 on the wire -> DWORD 0x0000_C322.
        assert_eq!(decode_port(0x0000_C322), 8899);
        assert_eq!(decode_port(0), 0);
    }

    #[test]
    fn pinned_ports_come_first_then_ascending() {
        let mut items = vec![
            item("0.0.0.0", 445, 4),
            item("127.0.0.1", 8899, 7),
            item("0.0.0.0", 135, 5),
            item("127.0.0.1", 9090, 8),
            item("0.0.0.0", 5040, 6),
            item("127.0.0.1", 11808, 9),
        ];
        sort_listeners(&mut items);
        let order: Vec<u16> = items.iter().map(|i| i.port).collect();
        assert_eq!(order, vec![11808, 9090, 8899, 135, 445, 5040]);
    }

    #[test]
    fn same_port_sorts_by_address_and_duplicates_are_kept() {
        let mut items = vec![
            item("::1", 9090, 1),
            item("127.0.0.1", 9090, 2),
            item("0.0.0.0", 9090, 3),
        ];
        sort_listeners(&mut items);
        assert_eq!(
            items.iter().map(|i| i.address.as_str()).collect::<Vec<_>>(),
            vec!["0.0.0.0", "127.0.0.1", "::1"]
        );
        assert_eq!(items.len(), 3, "both stacks stay visible");
    }

    #[test]
    fn wildcard_binding_is_recognised() {
        assert!(item("0.0.0.0", 8899, 1).is_wildcard());
        assert!(item("::", 8899, 1).is_wildcard());
        assert!(!item("127.0.0.1", 8899, 1).is_wildcard());
        assert!(!item("192.168.137.1", 8899, 1).is_wildcard());
        assert!(!item("::1", 8899, 1).is_wildcard());
    }

    #[test]
    fn the_live_table_is_readable_and_ordered() {
        let listeners = list_tcp_listeners().expect("table read succeeds");
        // Any Windows box running this test has at least the RPC endpoint mapper or a listening loopback.
        assert!(!listeners.is_empty(), "no listeners at all is not believable");
        let order: Vec<(u8, u16)> = listeners
            .iter()
            .map(|i| {
                let rank = PINNED_PORTS.iter().position(|p| *p == i.port).map_or(u8::MAX, |x| x as u8);
                (rank, i.port)
            })
            .collect();
        let mut sorted = order.clone();
        sorted.sort();
        assert_eq!(order, sorted, "listeners are not in pinned-then-ascending order");

        let ports = listening_ports().expect("ports");
        assert!(!ports.is_empty());
    }
}
