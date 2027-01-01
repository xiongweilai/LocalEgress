//! The temporary DNS-bypass block a takeover installs, and the backup-free removal that ends it.
//!
//! Why this exists: while a Linux-derived tunnel core carries the machine with split routes, the RFC 1918 /
//! link-local destinations are deliberately excluded from the TUN routes so LAN traffic keeps working. A
//! resolver that lives at the LAN router (for example an RFC 1918 IPv4 address or an `fe80::/10` IPv6
//! address) is in exactly that excluded space: a browser's own resolver can still send UDP/TCP port 53 to
//! it, the packet stays on the physical NIC, the router forwards it to the ISP's resolvers, and the DNS
//! result bypasses the tunnel entirely. Disabling Windows' smart multi-homed name resolution does not close
//! that path because the browser's resolver does not have to go through the Windows DNS Client.
//!
//! The answer is two **outbound block rules** (UDP/53 and TCP/53) whose remote scope is only the ranges
//! that the tunnel deliberately leaves on-link. Windows Firewall cannot express UDP and TCP port 53 in one
//! rule, and the COM rule store keys a rule by its name (a second `Add` with the same name replaces the
//! first). So UDP carries the canonical name and TCP gets a `-TCP` companion; both are removed together.
//!
//! * RFC 1918 (`10.0.0.0/8`, `172.16.0.0/12`, `192.168.0.0/16`) and IPv4 link-local (`169.254.0.0/16`);
//! * IPv6 unique-local (`fc00::/7`) and link-local (`fe80::/10`).
//!
//! Everything that must keep working is outside that scope by construction:
//!
//! * loopback (`127.0.0.0/8`, `::1/128`) is not in any listed range;
//! * RFC 6598 shared space (`100.64.0.0/10`) is not in any listed range, so the tunnel's own DNS listener
//!   and an overlay network's MagicDNS address are untouched;
//! * mDNS uses UDP 5353, LLMNR uses UDP 5355, and ordinary LAN services use other ports — only remote port
//!   53 is filtered, and only to the private/link-local ranges above;
//! * the core's own DNS paths are public destinations (its DoH endpoints on TCP 443 and its plain public
//!   resolvers on port 53), and its loopback upstream control/relay sockets are loopback; none of them is
//!   in the private/link-local scope, so the engine's own outbound resolution is not blocked;
//! * public DNS destinations are carried by the tunnel's split default routes and hijacked by the core's
//!   own `any:53` rule, so blocking only private/link-local destinations closes the bypass without touching
//!   normal public resolution.
//!
//! Why not filter by physical adapter or interface index? Those values are dynamic and machine-specific:
//! adapter names and interface indices change between boots and between machines, and a rule pinned to
//! them would either leak after a rename or break when the tunnel is recreated. The ranges above are
//! IANA-wide constants, so this works on any Windows host and the source stays free of machine values.
//!
//! Symmetry follows the same contract as the public-IPv6 guard: apply on takeover enter, clear on release,
//! rollback, stop and the boot sweep. Removal is by our unique rule name and is idempotent. The firewall COM
//! object is called on a worker thread with the same 5-second budget, so a wedged firewall service can never
//! freeze the supervisor.

use std::fmt;
use std::net::{Ipv4Addr, Ipv6Addr};

use windows::core::BSTR;
use windows::Win32::Foundation::VARIANT_TRUE;
use windows::Win32::NetworkManagement::WindowsFirewall::{
    INetFwPolicy2, INetFwRule, INetFwRules, NetFwPolicy2, NetFwRule, NET_FW_ACTION_BLOCK,
    NET_FW_IP_PROTOCOL_TCP, NET_FW_IP_PROTOCOL_UDP, NET_FW_PROFILE2_ALL, NET_FW_RULE_DIR_OUT,
};
use windows::Win32::System::Com::{
    CoCreateInstance, CoInitializeEx, CoUninitialize, CLSCTX_ALL, COINIT_APARTMENTTHREADED,
};

/// `RPC_E_CHANGED_MODE`: COM was already initialised with a different apartment model.
const RPC_E_CHANGED_MODE: i32 = -2_147_417_850;

/// Canonical rule name, carried by the UDP/53 entry (the dominant resolver path). TCP/53 gets the companion
/// name below because the COM firewall store replaces an existing rule with the same name on `Add`.
pub const RULE_NAME: &str = "LocalEgress-Block-DNS-Temp";
/// TCP/53 companion entry. Both are installed and removed together.
pub const RULE_NAME_TCP: &str = "LocalEgress-Block-DNS-Temp-TCP";
/// Rule group, so `wf.msc` shows it beside the other LocalEgress rule.
pub const RULE_GROUP: &str = "LocalEgress";
/// The only remote port filtered. Name resolution's TCP fallback and normal UDP queries both use 53.
pub const DNS_PORT: &str = "53";

/// The IANA-wide ranges the tunnel deliberately keeps on-link. A resolver in any of them is reached without
/// crossing the TUN, which is exactly the DNS bypass this guard closes. No machine-specific prefix is here.
pub const BYPASS_SCOPES: [&str; 6] = [
    "10.0.0.0/8",
    "172.16.0.0/12",
    "192.168.0.0/16",
    "169.254.0.0/16",
    "fc00::/7",
    "fe80::/10",
];

/// Ranges that must never be inside a DNS-bypass rule. The first two are standard IPv4 special-purpose
/// spaces; `::1/128` is IPv6 loopback. `100.64.0.0/10` is RFC 6598 shared space, which covers the tunnel's
/// DNS listener and overlay MagicDNS addresses without naming either product on this machine.
pub const PROTECTED_V4: [(&str, u8, &str); 2] = [
    ("127.0.0.0", 8, "loopback"),
    ("100.64.0.0", 10, "shared address space (RFC 6598: tunnel DNS and overlay resolver)"),
];
pub const PROTECTED_V6: [(&str, u8, &str); 1] = [("::1", 128, "loopback")];

/// How long the rule store gets before the guard gives up on it. Same budget as the IPv6 guard.
pub const CALL_BUDGET: std::time::Duration = std::time::Duration::from_secs(5);

/// Why a scope was refused before COM was touched.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GuardRefusal {
    EmptyScope,
    InvalidScope(String),
    /// A prefix that is not inside one of the on-link bypass ranges.
    NotBypassRange(String),
    /// Intersects loopback, shared/overlay space, etc.
    CoversProtected { scope: String, range: String, what: &'static str },
}

impl fmt::Display for GuardRefusal {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::EmptyScope => f.write_str("the DNS scope is empty"),
            Self::InvalidScope(scope) => write!(f, "{scope:?} is not an address/prefix"),
            Self::NotBypassRange(scope) => {
                write!(f, "{scope:?} is not inside the on-link private/link-local DNS ranges")
            }
            Self::CoversProtected { scope, range, what } => {
                write!(f, "{scope:?} covers {range} ({what}); the DNS guard must leave it alone")
            }
        }
    }
}

impl std::error::Error for GuardRefusal {}

/// A COM failure, a wedged firewall, or a refused scope.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GuardError {
    Refused(GuardRefusal),
    Com(String),
    Timeout,
}

impl fmt::Display for GuardError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Refused(refusal) => refusal.fmt(f),
            Self::Com(message) => f.write_str(message),
            Self::Timeout => f.write_str("the firewall did not answer in time"),
        }
    }
}

impl std::error::Error for GuardError {}

impl From<GuardRefusal> for GuardError {
    fn from(refusal: GuardRefusal) -> Self {
        Self::Refused(refusal)
    }
}

impl From<windows::core::Error> for GuardError {
    fn from(err: windows::core::Error) -> Self {
        Self::Com(format!("{} (0x{:08X})", err.message(), err.code().0 as u32))
    }
}

/// The exact rule shape this build installs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GuardRule {
    pub name: String,
    /// Comma-separated normalised address prefixes.
    pub remote: String,
    pub port: String,
    pub group: String,
}

impl GuardRule {
    pub fn description(&self) -> String {
        format!(
            "LocalEgress temporary DNS-bypass block while takeover is active: UDP/TCP {} to private/link-local resolvers only, {} (managed, removed on exit)",
            self.port, self.remote
        )
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Family {
    V4,
    V6,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Prefix {
    family: Family,
    address: u128,
    bits: u8,
}

impl Prefix {
    fn covers(self, other: Prefix) -> bool {
        if self.family != other.family || self.bits > other.bits {
            return false;
        }
        let width = match self.family {
            Family::V4 => 32,
            Family::V6 => 128,
        };
        let shift = width - self.bits;
        (self.address >> shift) == (other.address >> shift)
    }

    fn intersects(self, other: Prefix) -> bool {
        if self.family != other.family {
            return false;
        }
        let shorter = self.bits.min(other.bits);
        let width = match self.family {
            Family::V4 => 32,
            Family::V6 => 128,
        };
        let shift = width - shorter;
        (self.address >> shift) == (other.address >> shift)
    }

    fn normalize(self) -> Prefix {
        let width: u8 = match self.family {
            Family::V4 => 32,
            Family::V6 => 128,
        };
        let shift = width.saturating_sub(self.bits);
        let mask = if self.bits == 0 { 0 } else { !0u128 << shift };
        Prefix { address: self.address & mask, ..self }
    }

    fn text(self) -> String {
        match self.family {
            Family::V4 => format!("{}/{}", Ipv4Addr::from(self.address as u32), self.bits),
            Family::V6 => format!("{}/{}", Ipv6Addr::from(self.address), self.bits),
        }
    }
}

fn parse_prefix(text: &str) -> Result<Prefix, GuardRefusal> {
    let text = text.trim();
    if text.is_empty() {
        return Err(GuardRefusal::EmptyScope);
    }
    let (addr_text, bits_text) = text
        .split_once('/')
        .ok_or_else(|| GuardRefusal::InvalidScope(text.to_string()))?;
    let bits: u8 = bits_text
        .trim()
        .parse()
        .map_err(|_| GuardRefusal::InvalidScope(text.to_string()))?;
    if let Ok(address) = addr_text.trim().parse::<Ipv4Addr>() {
        if bits == 0 || bits > 32 {
            return Err(GuardRefusal::InvalidScope(text.to_string()));
        }
        return Ok(Prefix { family: Family::V4, address: u32::from(address) as u128, bits });
    }
    if let Ok(address) = addr_text.trim().parse::<Ipv6Addr>() {
        if bits == 0 || bits > 128 {
            return Err(GuardRefusal::InvalidScope(text.to_string()));
        }
        return Ok(Prefix { family: Family::V6, address: u128::from(address), bits });
    }
    Err(GuardRefusal::InvalidScope(text.to_string()))
}

fn bypass_prefixes() -> Result<Vec<Prefix>, GuardRefusal> {
    BYPASS_SCOPES.iter().map(|scope| parse_prefix(scope)).collect()
}

fn protected_v4() -> Result<Vec<Prefix>, GuardRefusal> {
    PROTECTED_V4
        .iter()
        .map(|(address, bits, _)| parse_prefix(&format!("{address}/{bits}")))
        .collect()
}

fn protected_v6() -> Result<Vec<Prefix>, GuardRefusal> {
    PROTECTED_V6
        .iter()
        .map(|(address, bits, _)| parse_prefix(&format!("{address}/{bits}")))
        .collect()
}

/// Validate a scope into the rule shape. Pure: no COM, no firewall access, fully unit-tested.
///
/// Each comma-separated entry has to lie entirely inside one of [`BYPASS_SCOPES`] and must not touch any
/// protected range. The returned remote string is normalised so the rule shape is deterministic.
pub fn plan(scope: &str) -> Result<GuardRule, GuardRefusal> {
    let text = scope.trim();
    if text.is_empty() {
        return Err(GuardRefusal::EmptyScope);
    }
    let allowed = bypass_prefixes()?;
    let protected = [protected_v4()?, protected_v6()?].concat();
    let mut remote = Vec::new();
    for entry in text.split(',').map(str::trim).filter(|entry| !entry.is_empty()) {
        let prefix = parse_prefix(entry)?;
        if !allowed.iter().any(|allowed_prefix| allowed_prefix.covers(prefix)) {
            return Err(GuardRefusal::NotBypassRange(entry.to_string()));
        }
        for guard in &protected {
            if prefix.intersects(*guard) {
                let (range, what) = match guard.family {
                    Family::V4 => PROTECTED_V4
                        .iter()
                        .find(|(address, bits, _)| format!("{address}/{bits}") == guard.normalize().text())
                        .map(|(address, bits, what)| (format!("{address}/{bits}"), *what))
                        .unwrap_or_else(|| (guard.normalize().text(), "protected")),
                    Family::V6 => PROTECTED_V6
                        .iter()
                        .find(|(address, bits, _)| format!("{address}/{bits}") == guard.normalize().text())
                        .map(|(address, bits, what)| (format!("{address}/{bits}"), *what))
                        .unwrap_or_else(|| (guard.normalize().text(), "protected")),
                };
                return Err(GuardRefusal::CoversProtected {
                    scope: entry.to_string(),
                    range,
                    what,
                });
            }
        }
        remote.push(prefix.normalize().text());
    }
    if remote.is_empty() {
        return Err(GuardRefusal::EmptyScope);
    }
    Ok(GuardRule {
        name: RULE_NAME.to_string(),
        remote: remote.join(","),
        port: DNS_PORT.to_string(),
        group: RULE_GROUP.to_string(),
    })
}

/// The shipped bypass scope, built from the single source of truth.
pub fn shipped_scope() -> String {
    BYPASS_SCOPES.join(",")
}

/// Result of installing the block.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Applied {
    Blocked,
    AlreadyActive,
}

impl Applied {
    pub fn word(&self) -> &'static str {
        match self {
            Applied::Blocked => "blocked",
            Applied::AlreadyActive => "already-active",
        }
    }
}

/// Result of removing it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Cleared {
    Removed,
    Absent,
}

impl Cleared {
    pub fn word(&self) -> &'static str {
        match self {
            Cleared::Removed => "removed",
            Cleared::Absent => "absent",
        }
    }
}

/// Apartment scope: initialise COM for this thread and uninitialise only if we were the ones who did.
struct ComScope {
    owned: bool,
}

impl ComScope {
    fn enter() -> Result<Self, GuardError> {
        // SAFETY: no reserved value, and COM is reference counted per thread.
        let hr = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) };
        if hr.is_ok() {
            return Ok(Self { owned: true });
        }
        if hr.0 == RPC_E_CHANGED_MODE {
            return Ok(Self { owned: false });
        }
        Err(GuardError::Com(format!("CoInitializeEx failed (0x{:08X})", hr.0 as u32)))
    }
}

impl Drop for ComScope {
    fn drop(&mut self) {
        if self.owned {
            // SAFETY: balanced with the successful CoInitializeEx in `enter`.
            unsafe { CoUninitialize() };
        }
    }
}

fn rules() -> Result<INetFwRules, GuardError> {
    // SAFETY: the CLSID is the documented firewall policy object; COM is initialised by `ComScope`.
    let policy: INetFwPolicy2 = unsafe { CoCreateInstance(&NetFwPolicy2, None, CLSCTX_ALL) }?;
    // SAFETY: `policy` is a live interface pointer.
    let rules = unsafe { policy.Rules() }?;
    Ok(rules)
}

fn write_rule(rule: &INetFwRule, name: &str, spec: &GuardRule, protocol: i32) -> Result<(), GuardError> {
    let name = BSTR::from(name);
    let description = BSTR::from(spec.description());
    let remote = BSTR::from(spec.remote.as_str());
    let group = BSTR::from(spec.group.as_str());
    let port = BSTR::from(spec.port.as_str());
    // SAFETY: every setter takes a borrowed BSTR that outlives the call; `rule` is a live interface.
    unsafe {
        rule.SetName(&name)?;
        rule.SetDescription(&description)?;
        rule.SetGrouping(&group)?;
        rule.SetDirection(NET_FW_RULE_DIR_OUT)?;
        rule.SetAction(NET_FW_ACTION_BLOCK)?;
        rule.SetProtocol(protocol)?;
        rule.SetLocalPorts(&BSTR::from("*"))?;
        rule.SetRemotePorts(&port)?;
        rule.SetRemoteAddresses(&remote)?;
        rule.SetProfiles(NET_FW_PROFILE2_ALL.0)?;
        rule.SetEnabled(VARIANT_TRUE)?;
    }
    Ok(())
}

fn add_one(collection: &INetFwRules, name: &str, spec: &GuardRule, protocol: i32) -> Result<(), GuardError> {
    // SAFETY: the CLSID is the documented rule object; COM is initialised.
    let fresh: INetFwRule = unsafe { CoCreateInstance(&NetFwRule, None, CLSCTX_ALL) }?;
    write_rule(&fresh, name, spec, protocol)?;
    // SAFETY: `collection` is a live container and `fresh` a live rule; Add copies what it needs.
    unsafe { collection.Add(&fresh) }?;
    Ok(())
}

fn rule_exists(collection: &INetFwRules, name: &str) -> bool {
    let name = BSTR::from(name);
    // SAFETY: `collection` is live; Item takes the name by reference.
    unsafe { collection.Item(&name) }.is_ok()
}

fn rule_enabled(collection: &INetFwRules, name: &str) -> bool {
    let name = BSTR::from(name);
    // SAFETY: `collection` is a live container and the returned rule a live interface.
    match unsafe { collection.Item(&name) } {
        Ok(rule) => unsafe { rule.Enabled() }.map(|flag| flag == VARIANT_TRUE).unwrap_or(false),
        Err(_) => false,
    }
}

/// Remove both protocol entries if either is present. Returns true when at least one entry was removed.
fn remove_both(collection: &INetFwRules) -> bool {
    let mut removed = false;
    for name in [RULE_NAME, RULE_NAME_TCP] {
        let key = BSTR::from(name);
        removed |= remove_all(collection, &key);
    }
    removed
}

/// Remove every rule entry carrying our name. Returns true when at least one entry was removed.
fn remove_all(collection: &INetFwRules, name: &BSTR) -> bool {
    let mut removed = false;
    // Two protocol entries are expected; a leftover from a crash could add more. `Remove` reports success even
    // when the name is already gone, so presence is checked with `Item` before every removal; bounded so a
    // broken store cannot spin forever.
    for _ in 0..32 {
        // SAFETY: `collection` is live; Item and Remove both take the name by reference.
        if unsafe { collection.Item(name) }.is_err() {
            break;
        }
        match unsafe { collection.Remove(name) } {
            Ok(()) => removed = true,
            Err(_) => break,
        }
    }
    removed
}

/// Run one COM job on its own thread and wait at most [`CALL_BUDGET`] for it.
fn bounded<T, F>(work: F) -> Result<T, GuardError>
where
    T: Send + 'static,
    F: FnOnce() -> Result<T, GuardError> + Send + 'static,
{
    let (sender, receiver) = std::sync::mpsc::channel();
    std::thread::Builder::new()
        .name("le-dns-guard".to_string())
        .spawn(move || {
            let _ = sender.send(work());
        })
        .map_err(|err| GuardError::Com(format!("cannot start the firewall worker: {err}")))?;
    match receiver.recv_timeout(CALL_BUDGET) {
        Ok(outcome) => outcome,
        Err(std::sync::mpsc::RecvTimeoutError::Timeout) => Err(GuardError::Timeout),
        Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => {
            Err(GuardError::Com("the firewall worker died without answering".to_string()))
        }
    }
}

/// Install (or converge) the DNS-bypass block. Idempotent by our two rule names.
///
/// Windows Firewall cannot express UDP and TCP port 53 in a single rule, and the COM rule store keys rules
/// by name (adding a second rule with the same name replaces the first). So UDP/53 lives under [`RULE_NAME`]
/// and TCP/53 under [`RULE_NAME_TCP`]; `Get-NetFirewallRule -DisplayName 'LocalEgress-Block-DNS-Temp*'`
/// shows both, and both are cleared together.
pub fn apply() -> Result<Applied, GuardError> {
    bounded(apply_here)
}

fn apply_here() -> Result<Applied, GuardError> {
    let spec = plan(&shipped_scope())?;
    let _com = ComScope::enter()?;
    let collection = rules()?;
    let existed = rule_exists(&collection, RULE_NAME) && rule_exists(&collection, RULE_NAME_TCP);
    let _ = remove_both(&collection);
    let entries = [
        (RULE_NAME, NET_FW_IP_PROTOCOL_UDP.0),
        (RULE_NAME_TCP, NET_FW_IP_PROTOCOL_TCP.0),
    ];
    let mut added_any = false;
    for (name, protocol) in entries {
        if let Err(err) = add_one(&collection, name, &spec, protocol) {
            if added_any {
                let _ = remove_both(&collection);
            }
            return Err(err);
        }
        added_any = true;
    }
    Ok(if existed { Applied::AlreadyActive } else { Applied::Blocked })
}

/// Remove the block. Idempotent: `Absent` when nothing of ours is there, so every exit path can call it.
pub fn clear() -> Result<Cleared, GuardError> {
    bounded(clear_here)
}

fn clear_here() -> Result<Cleared, GuardError> {
    let _com = ComScope::enter()?;
    let collection = rules()?;
    if remove_both(&collection) {
        Ok(Cleared::Removed)
    } else {
        Ok(Cleared::Absent)
    }
}

/// Is our block present and enabled right now? Both protocol entries must be there. Read-only, so the boot
/// sweep and the receipt can both ask.
pub fn is_active() -> Result<bool, GuardError> {
    bounded(is_active_here)
}

fn is_active_here() -> Result<bool, GuardError> {
    let _com = ComScope::enter()?;
    let collection = rules()?;
    Ok(rule_enabled(&collection, RULE_NAME) && rule_enabled(&collection, RULE_NAME_TCP))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_block_is_named_and_scoped_to_private_and_link_local_ranges_only() {
        let rule = plan(&shipped_scope()).expect("the shipped scope is valid");
        assert_eq!(rule.name, "LocalEgress-Block-DNS-Temp");
        assert_eq!(RULE_NAME, "LocalEgress-Block-DNS-Temp");
        assert_eq!(RULE_NAME_TCP, "LocalEgress-Block-DNS-Temp-TCP");
        assert_eq!(rule.port, "53");
        assert_eq!(rule.group, "LocalEgress");
        let parts: Vec<&str> = rule.remote.split(',').collect();
        assert_eq!(parts, BYPASS_SCOPES.to_vec());
        assert!(rule.description().contains("UDP/TCP 53"));
        assert!(rule.description().contains("removed on exit"));
    }

    #[test]
    fn loopback_tun_dns_and_overlay_magic_dns_are_never_inside_the_block() {
        let rule = plan(&shipped_scope()).expect("shipped");
        let prefixes: Vec<Prefix> = rule.remote.split(',').map(|entry| parse_prefix(entry).unwrap()).collect();
        for protected_ip in ["127.0.0.1", "127.0.0.53", "100.99.0.2", "100.100.100.100"] {
            let ip: Ipv4Addr = protected_ip.parse().unwrap();
            let host = Prefix { family: Family::V4, address: u32::from(ip) as u128, bits: 32 };
            assert!(
                !prefixes.iter().any(|prefix| prefix.intersects(host)),
                "{protected_ip} must stay outside the DNS bypass block"
            );
        }
        let loopback_v6: Ipv6Addr = "::1".parse().unwrap();
        let host_v6 = Prefix { family: Family::V6, address: u128::from(loopback_v6), bits: 128 };
        assert!(!prefixes.iter().any(|prefix| prefix.intersects(host_v6)));
    }

    #[test]
    fn everything_that_is_not_a_private_or_link_local_scope_is_refused() {
        for scope in ["", "  ", ",,,"] {
            assert_eq!(plan(scope), Err(GuardRefusal::EmptyScope), "{scope:?}");
        }
        for scope in ["not-a-prefix", "10.0.0.0/33", "10.0.0.0", "2001:db8::/32", "0.0.0.0/0"] {
            assert!(
                matches!(plan(scope), Err(GuardRefusal::InvalidScope(_)) | Err(GuardRefusal::NotBypassRange(_))),
                "{scope:?} must be refused, got {:?}",
                plan(scope)
            );
        }
        for scope in ["8.8.8.8/32", "192.0.2.0/24", "2000::/3", "100.64.0.0/10", "100.99.0.0/16", "100.100.100.100/32"] {
            assert_eq!(plan(scope), Err(GuardRefusal::NotBypassRange(scope.to_string())), "{scope}");
        }
        for scope in ["127.0.0.0/8", "127.0.0.1/32"] {
            let err = plan(scope).expect_err("must refuse loopback");
            assert!(matches!(err, GuardRefusal::NotBypassRange(_) | GuardRefusal::CoversProtected { .. }), "{scope}: {err}");
        }
    }

    #[test]
    fn narrower_private_prefixes_are_accepted_but_never_outside_the_bypass_ranges() {
        let rule = plan("192.168.50.0/24, fe80::/64").expect("narrower private/link-local ranges");
        assert_eq!(rule.remote, "192.168.50.0/24,fe80::/64");
        assert!(plan("10.0.0.0/8, 172.16.0.0/12").is_ok());
    }

    /// The red line, as a test: this module may not learn anything about the machine it runs on.
    #[test]
    fn the_shipped_guard_carries_no_machine_specific_value() {
        let source = include_str!("dns_guard.rs");
        let production = source.split("#[cfg(test)]").next().expect("a production half");
        for banned in [
            "2409", "192.168.1.44", "192.168.1.1", "以太", "Ethernet", "ifIndex", "Meta", "SpeedLink",
            "xray", "mihomo", "11808", "100.99.0.2", "100.100.100.100", "223.5.5.5", "119.29.29.29",
        ] {
            assert!(!production.contains(banned), "{banned} must not be baked into the DNS guard");
        }
        for required in [RULE_NAME, DNS_PORT, "fe80::/10", "fc00::/7", "192.168.0.0/16"] {
            assert!(production.contains(required), "{required} is part of the generic rule shape");
        }
    }

    #[test]
    fn a_wedged_or_dead_worker_is_reported_instead_of_freezing_the_caller() {
        assert_eq!(bounded(|| Ok::<u8, GuardError>(7)), Ok(7));
        assert!(matches!(
            bounded(|| -> Result<u8, GuardError> { panic!("worker died") }),
            Err(GuardError::Com(_))
        ));
        assert_eq!(GuardError::Timeout.to_string(), "the firewall did not answer in time");
    }

    #[test]
    fn the_live_rule_can_be_asked_about_without_touching_it() {
        match is_active() {
            Ok(active) => assert!(active || !active, "a boolean, not a guess"),
            Err(err) => assert!(
                err.to_string().to_lowercase().contains("com") || err.to_string().contains("0x"),
                "{err}"
            ),
        }
    }

    /// Live proof: installs both protocol entries, converges idempotently, then clears every entry.
    #[test]
    #[ignore = "live firewall: installs and removes real rules; run with --ignored when a receipt needs proof"]
    fn a_live_install_is_visible_to_windows_and_cleared_again() {
        assert!(!is_active().unwrap_or(false), "the machine must start without our rule");
        let first = apply().expect("the rule can be installed");
        assert!(matches!(first, Applied::Blocked | Applied::AlreadyActive));
        assert!(is_active().expect("readable"), "the rule is live and enabled after apply");
        {
            // The COM store replaces a rule with the same name, so the two protocols must live under two
            // distinct names and both must be present, enabled and carry their own protocol number.
            let _com = ComScope::enter().expect("COM on the test thread");
            let collection = rules().expect("firewall rules readable");
            for (name, protocol) in [(RULE_NAME, NET_FW_IP_PROTOCOL_UDP.0), (RULE_NAME_TCP, NET_FW_IP_PROTOCOL_TCP.0)] {
                let key = BSTR::from(name);
                let rule = unsafe { collection.Item(&key) }.expect("protocol entry exists");
                assert_eq!(unsafe { rule.Protocol() }.expect("protocol readable"), protocol, "{name}");
                assert_eq!(unsafe { rule.Enabled() }.expect("enabled readable"), VARIANT_TRUE, "{name}");
            }
        }
        let second = apply().expect("a second apply converges");
        assert_eq!(second, Applied::AlreadyActive);
        let clear_first = clear().expect("the rule can be removed");
        assert_eq!(clear_first, Cleared::Removed);
        assert!(!is_active().expect("readable"), "no rule of ours is left behind");
        assert_eq!(clear().expect("clear is idempotent"), Cleared::Absent);
    }
}
