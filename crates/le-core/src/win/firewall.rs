//! Windows Firewall rules for the hotspot proxy, through `INetFwPolicy2`.
//!
//! Contract §7: one inbound TCP allow rule per hotspot port, named `LocalEgress-Hotspot-<port>`, scoped to
//! the hotspot subnet (typically `192.168.137.0/24`). The shipped build shelled out to `netsh advfirewall`
//! and parsed localized output; this module talks to the same COM API the firewall MMC uses, so the rule is
//! created once and then **converged by name** — an existing rule with our name is rewritten to the exact
//! shape we want (narrowing a previously wide rule included) instead of piling up duplicates.
//!
//! The parameters are validated in safe Rust first. `0.0.0.0`, `::`, an empty CIDR, a `/0` scope and port 0
//! are refused before COM is even initialised, because a rule scoped to "any remote address" would expose
//! the proxy to whatever network the machine joins next.

use std::fmt;
use std::net::{Ipv4Addr, Ipv6Addr};

use windows::core::BSTR;
use windows::Win32::Foundation::VARIANT_TRUE;
use windows::Win32::NetworkManagement::WindowsFirewall::{
    INetFwPolicy2, INetFwRule, INetFwRules, NetFwPolicy2, NetFwRule, NET_FW_ACTION_ALLOW,
    NET_FW_IP_PROTOCOL_TCP, NET_FW_PROFILE2_ALL, NET_FW_RULE_DIR_IN,
};
use windows::Win32::System::Com::{
    CoCreateInstance, CoInitializeEx, CoUninitialize, CLSCTX_ALL, COINIT_APARTMENTTHREADED,
};

use super::WinError;

/// `RPC_E_CHANGED_MODE`: COM was already initialised with a different apartment model.
const RPC_E_CHANGED_MODE: i32 = -2_147_417_850;
/// Rule name prefix, then the port.
pub const RULE_PREFIX: &str = "LocalEgress-Hotspot-";
/// Rule group, so the GUI's `wf.msc` view can filter them.
pub const RULE_GROUP: &str = "LocalEgress";

/// Why a rule request was refused before COM was touched.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FirewallRefusal {
    EmptyBind,
    /// `0.0.0.0` / `::`: a proxy that listens everywhere is not a hotspot proxy.
    UnspecifiedBind(String),
    InvalidBind(String),
    InvalidPort(u16),
    EmptyRemote,
    /// `0.0.0.0/0`, `::/0` or an unspecified host: a rule open to every network.
    UnspecifiedRemote(String),
    InvalidRemote(String),
}

impl fmt::Display for FirewallRefusal {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::EmptyBind => f.write_str("bind address is empty"),
            Self::UnspecifiedBind(bind) => {
                write!(f, "refusing to bind {bind:?}: the hotspot proxy must not listen on every interface")
            }
            Self::InvalidBind(bind) => write!(f, "bind address {bind:?} is not an IPv4 address"),
            Self::InvalidPort(port) => write!(f, "port {port} is not a usable TCP port"),
            Self::EmptyRemote => f.write_str("remote address scope is empty"),
            Self::UnspecifiedRemote(scope) => {
                write!(f, "refusing remote scope {scope:?}: it would open the port to every network")
            }
            Self::InvalidRemote(scope) => write!(f, "remote scope {scope:?} is not an address/CIDR list"),
        }
    }
}

/// A COM failure or a refused request.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FirewallError {
    Refused(FirewallRefusal),
    Com(String),
    Win(WinError),
}

impl fmt::Display for FirewallError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Refused(refusal) => refusal.fmt(f),
            Self::Com(message) => f.write_str(message),
            Self::Win(err) => err.fmt(f),
        }
    }
}

impl std::error::Error for FirewallError {}

impl From<FirewallRefusal> for FirewallError {
    fn from(refusal: FirewallRefusal) -> Self {
        Self::Refused(refusal)
    }
}

impl From<windows::core::Error> for FirewallError {
    fn from(err: windows::core::Error) -> Self {
        Self::Com(format!("{} (0x{:08X})", err.message(), err.code().0 as u32))
    }
}

/// The exact rule shape a request resolves to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HotspotRule {
    pub name: String,
    pub port: u16,
    /// Normalised, comma-separated CIDR list, e.g. `192.168.137.0/24`.
    pub remote: String,
    pub bind_ip: Ipv4Addr,
}

impl HotspotRule {
    pub fn description(&self) -> String {
        format!(
            "LocalEgress hotspot proxy, {} -> port {} (managed, do not edit)",
            self.bind_ip, self.port
        )
    }
}

/// `LocalEgress-Hotspot-<port>`.
pub fn rule_name(port: u16) -> String {
    format!("{RULE_PREFIX}{port}")
}

/// Validate a request and normalise it into the rule shape. Pure: no COM, no firewall access.
pub fn plan(bind_ip: &str, port: u16, remote_cidr: &str) -> Result<HotspotRule, FirewallRefusal> {
    let bind_text = bind_ip.trim();
    if bind_text.is_empty() {
        return Err(FirewallRefusal::EmptyBind);
    }
    // Checked before parsing so `::` is reported as "every interface", not as "not an IPv4 address".
    if bind_text == "0.0.0.0" || bind_text == "::" {
        return Err(FirewallRefusal::UnspecifiedBind(bind_text.to_string()));
    }
    let bind: Ipv4Addr = bind_text
        .parse()
        .map_err(|_| FirewallRefusal::InvalidBind(bind_text.to_string()))?;
    if bind.is_unspecified() {
        return Err(FirewallRefusal::UnspecifiedBind(bind_text.to_string()));
    }
    if port == 0 {
        return Err(FirewallRefusal::InvalidPort(port));
    }

    let remote_text = remote_cidr.trim();
    if remote_text.is_empty() {
        return Err(FirewallRefusal::EmptyRemote);
    }
    let mut scopes = Vec::new();
    for part in remote_text.split(',') {
        scopes.push(normalise_scope(part.trim())?);
    }
    Ok(HotspotRule {
        name: rule_name(port),
        port,
        remote: scopes.join(","),
        bind_ip: bind,
    })
}

/// One `address/prefix` entry, validated and rewritten in canonical form.
fn normalise_scope(scope: &str) -> Result<String, FirewallRefusal> {
    if scope.is_empty() {
        return Err(FirewallRefusal::EmptyRemote);
    }
    let (address_text, prefix_text) = match scope.split_once('/') {
        Some((address, prefix)) => (address.trim(), Some(prefix.trim())),
        None => (scope, None),
    };
    if address_text == "::" || address_text == "0.0.0.0" {
        return Err(FirewallRefusal::UnspecifiedRemote(scope.to_string()));
    }

    if let Ok(v4) = address_text.parse::<Ipv4Addr>() {
        let prefix: u8 = match prefix_text {
            Some(text) => text
                .parse()
                .map_err(|_| FirewallRefusal::InvalidRemote(scope.to_string()))?,
            None => 32,
        };
        if prefix > 32 {
            return Err(FirewallRefusal::InvalidRemote(scope.to_string()));
        }
        if prefix == 0 || v4.is_unspecified() {
            return Err(FirewallRefusal::UnspecifiedRemote(scope.to_string()));
        }
        return Ok(format!("{v4}/{prefix}"));
    }
    if let Ok(v6) = address_text.parse::<Ipv6Addr>() {
        let prefix: u8 = match prefix_text {
            Some(text) => text
                .parse()
                .map_err(|_| FirewallRefusal::InvalidRemote(scope.to_string()))?,
            None => 128,
        };
        if prefix > 128 {
            return Err(FirewallRefusal::InvalidRemote(scope.to_string()));
        }
        if prefix == 0 || v6.is_unspecified() {
            return Err(FirewallRefusal::UnspecifiedRemote(scope.to_string()));
        }
        return Ok(format!("{v6}/{prefix}"));
    }
    Err(FirewallRefusal::InvalidRemote(scope.to_string()))
}

/// Apartment scope: initialise COM for this thread and uninitialise only if we were the ones who did.
struct ComScope {
    owned: bool,
}

impl ComScope {
    fn enter() -> Result<Self, FirewallError> {
        // SAFETY: no reserved value, and COM is reference counted per thread.
        let hr = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) };
        if hr.is_ok() {
            return Ok(Self { owned: true });
        }
        if hr.0 == RPC_E_CHANGED_MODE {
            // Another library already put this thread in the MTA; the firewall rules object works there too.
            return Ok(Self { owned: false });
        }
        Err(FirewallError::Com(format!("CoInitializeEx failed (0x{:08X})", hr.0 as u32)))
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

fn rules() -> Result<INetFwRules, FirewallError> {
    // SAFETY: the CLSID is the documented firewall policy object; COM is initialised by `ComScope`.
    let policy: INetFwPolicy2 = unsafe { CoCreateInstance(&NetFwPolicy2, None, CLSCTX_ALL) }?;
    // SAFETY: `policy` is a live interface pointer.
    let rules = unsafe { policy.Rules() }?;
    Ok(rules)
}

fn write_rule(rule: &INetFwRule, spec: &HotspotRule) -> Result<(), FirewallError> {
    let name = BSTR::from(spec.name.as_str());
    let description = BSTR::from(spec.description());
    let ports = BSTR::from(spec.port.to_string());
    let remote = BSTR::from(spec.remote.as_str());
    let group = BSTR::from(RULE_GROUP);
    // SAFETY: every setter takes a borrowed BSTR that outlives the call; `rule` is a live interface.
    unsafe {
        rule.SetName(&name)?;
        rule.SetDescription(&description)?;
        rule.SetGrouping(&group)?;
        rule.SetDirection(NET_FW_RULE_DIR_IN)?;
        rule.SetAction(NET_FW_ACTION_ALLOW)?;
        rule.SetProtocol(NET_FW_IP_PROTOCOL_TCP.0)?;
        rule.SetLocalPorts(&ports)?;
        rule.SetRemoteAddresses(&remote)?;
        rule.SetProfiles(NET_FW_PROFILE2_ALL.0)?;
        rule.SetEnabled(VARIANT_TRUE)?;
    }
    Ok(())
}

/// Create or converge the inbound rule for `port`.
///
/// A rule that already carries our name is rewritten to the requested shape; a missing one is created. The
/// returned spec is what the firewall now holds.
pub fn ensure_hotspot_rules(
    bind_ip: &str,
    port: u16,
    remote_cidr: &str,
) -> Result<HotspotRule, FirewallError> {
    let spec = plan(bind_ip, port, remote_cidr)?;
    let _com = ComScope::enter()?;
    let collection = rules()?;
    let name = BSTR::from(spec.name.as_str());

    // SAFETY: `collection` is a live rules container.
    match unsafe { collection.Item(&name) } {
        Ok(existing) => {
            write_rule(&existing, &spec)?;
            Ok(spec)
        }
        Err(_) => {
            // SAFETY: the CLSID is the documented rule object; COM is initialised.
            let fresh: INetFwRule = unsafe { CoCreateInstance(&NetFwRule, None, CLSCTX_ALL) }?;
            write_rule(&fresh, &spec)?;
            // SAFETY: `collection` is a live container and `fresh` a live rule; Add copies what it needs.
            unsafe { collection.Add(&fresh) }?;
            Ok(spec)
        }
    }
}

/// Remove the rule for `port`. `Ok(false)` means there was nothing to remove.
pub fn remove_hotspot_rules(port: u16) -> Result<bool, FirewallError> {
    if port == 0 {
        return Err(FirewallError::Refused(FirewallRefusal::InvalidPort(0)));
    }
    let _com = ComScope::enter()?;
    let collection = rules()?;
    let name = BSTR::from(rule_name(port).as_str());
    // SAFETY: `collection` is live; Remove takes the name by reference.
    match unsafe { collection.Remove(&name) } {
        Ok(()) => Ok(true),
        // The firewall reports a missing name as a plain failure; that is "already gone", not an error.
        Err(_) => Ok(false),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_normal_hotspot_request_plans_one_narrow_rule() {
        let spec = plan("192.168.137.1", 8899, "192.168.137.0/24").expect("valid");
        assert_eq!(spec.name, "LocalEgress-Hotspot-8899");
        assert_eq!(spec.port, 8899);
        assert_eq!(spec.remote, "192.168.137.0/24");
        assert_eq!(spec.bind_ip, Ipv4Addr::new(192, 168, 137, 1));
        assert!(spec.description().contains("8899"));
        assert_eq!(rule_name(8899), RULE_PREFIX.to_string() + "8899");
    }

    #[test]
    fn every_bind_address_is_refused() {
        for bind in ["0.0.0.0", "::", " 0.0.0.0 "] {
            let err = plan(bind, 8899, "192.168.137.0/24").expect_err("must refuse");
            assert!(matches!(err, FirewallRefusal::UnspecifiedBind(_)), "{bind}: {err}");
        }
        assert_eq!(plan("", 8899, "192.168.137.0/24"), Err(FirewallRefusal::EmptyBind));
        assert_eq!(
            plan("not-an-ip", 8899, "192.168.137.0/24"),
            Err(FirewallRefusal::InvalidBind("not-an-ip".to_string()))
        );
    }

    #[test]
    fn open_or_empty_scopes_are_refused() {
        for scope in ["", "  ", "0.0.0.0/0", "::/0", "0.0.0.0/24", "::", "any"] {
            let err = plan("192.168.137.1", 8899, scope).expect_err("must refuse");
            match scope {
                "" | "  " => assert_eq!(err, FirewallRefusal::EmptyRemote, "{scope:?}"),
                "any" => assert!(matches!(err, FirewallRefusal::InvalidRemote(_)), "{scope:?}"),
                _ => assert!(matches!(err, FirewallRefusal::UnspecifiedRemote(_)), "{scope:?}"),
            }
        }
        assert!(plan("192.168.137.1", 8899, "192.168.137.0/33").is_err());
        assert!(plan("192.168.137.1", 8899, "192.168.137.0/24,,10.0.0.0/8").is_err());
    }

    #[test]
    fn zero_port_is_refused() {
        assert_eq!(
            plan("192.168.137.1", 0, "192.168.137.0/24"),
            Err(FirewallRefusal::InvalidPort(0))
        );
        assert_eq!(remove_hotspot_rules(0), Err(FirewallError::Refused(FirewallRefusal::InvalidPort(0))));
    }

    #[test]
    fn scopes_are_normalised_and_lists_survive() {
        assert_eq!(
            plan("192.168.137.1", 8899, " 192.168.137.0/24 , 10.1.0.0/16 ").expect("valid").remote,
            "192.168.137.0/24,10.1.0.0/16"
        );
        assert_eq!(plan("192.168.137.1", 8899, "192.168.137.1").expect("host").remote, "192.168.137.1/32");
        assert_eq!(plan("192.168.137.1", 8899, "fe80::/64").expect("v6").remote, "fe80::/64");
    }
}
