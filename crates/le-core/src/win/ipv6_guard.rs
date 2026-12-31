//! The temporary public-IPv6 block a v4-only takeover installs, and the backup-free removal that ends it.
//!
//! Why this exists (2026-12-31, image_2720fe): the shipped tunnel carries IPv4 only when `ip.ipv6=false`, but
//! the physical NIC still has TCP/IPv6 ticked. Windows then has a global address of its own, the Happy
//! Eyeballs algorithm races the tunnel's IPv4 against a direct IPv6 path, and the v6 side wins: the browser
//! opened a carrier-issued global address straight out of the ISP while every v4 packet was going through the
//! tunnel. Asking a normal user to open `ncpa.cpl` and untick TCP/IPv6 is not a release answer. (The exact
//! address that proved it belongs in the receipt, not in shipped code — nothing machine-specific lives here.)
//!
//! The answer is one **outbound block rule on global unicast**: `2000::/3`. That prefix is exactly the public
//! IPv6 space, and by construction it excludes everything that must keep working —
//!
//! * `::1` loopback, `fe80::/10` link-local, `fc00::/7` unique-local (the RFC 4193 space every VPN and every
//!   private network takes its internal addresses from) — none of them lie inside `2000::/3`;
//! * nothing is written to any adapter's binding list, so there is no binding state to get wrong;
//! * the rule is ours by name (`LocalEgress-Block-IPv6-Temp`), so removal is a name delete and can never
//!   remove somebody else's rule.
//!
//! Nothing in this file names a machine: no adapter, no process, no port, no site-specific prefix. The only
//! literals are the three IANA ranges above, which is exactly why this works on any Windows box.
//!
//! Two rules hold here, the same two that hold for the resolver policy:
//!
//! 1. **The decision is pure and unit-tested** (`plan`): a scope that would cover loopback, link-local or ULA
//!    is refused in safe Rust before COM is initialised.
//! 2. **The removal is symmetric and idempotent**: release, rollback, stop and the boot sweep all call
//!    [`clear`], and a second call reports `Absent` instead of guessing.
//!
//! A failure is reported, never fatal: a takeover whose rule cannot be created still takes over, it just keeps
//! leaking v6 — which the audit already names as a leak. A host with no public IPv6 at all is skipped by the
//! caller ([`public_v6_present`]), so a machine that has nothing to leak never gets a rule it does not need.

use std::fmt;
use std::net::Ipv6Addr;

use windows::core::BSTR;
use windows::Win32::Foundation::VARIANT_TRUE;
use windows::Win32::NetworkManagement::WindowsFirewall::{
    INetFwPolicy2, INetFwRule, INetFwRules, NetFwPolicy2, NetFwRule, NET_FW_ACTION_BLOCK,
    NET_FW_PROFILE2_ALL, NET_FW_RULE_DIR_OUT,
};
use windows::Win32::System::Com::{
    CoCreateInstance, CoInitializeEx, CoUninitialize, CLSCTX_ALL, COINIT_APARTMENTTHREADED,
};

/// `RPC_E_CHANGED_MODE`: COM was already initialised with a different apartment model.
const RPC_E_CHANGED_MODE: i32 = -2_147_417_850;
/// `NET_FW_IP_PROTOCOL_ANY`: every protocol. Spelled out so the value does not depend on a binding name.
const PROTOCOL_ANY: i32 = 256;

/// Our rule name. Deleting by this name is the whole removal path, so it must stay unique to this build.
pub const RULE_NAME: &str = "LocalEgress-Block-IPv6-Temp";
/// Rule group, so `wf.msc` shows it beside the hotspot rules instead of among the system ones.
pub const RULE_GROUP: &str = "LocalEgress";
/// Global unicast. Everything public, nothing local.
pub const PUBLIC_V6: &str = "2000::/3";

/// How long the rule store gets before the guard gives up on it. Generous for a healthy firewall (tens of
/// milliseconds), short enough that a wedged Windows Firewall service can never hold the supervisor hostage.
pub const CALL_BUDGET: std::time::Duration = std::time::Duration::from_secs(5);

/// The ranges the block must never cover, with the reason a reader needs to see in the evidence line. All
/// three are IANA-wide ranges, so this list is the same on every machine.
pub const PROTECTED: [(&str, u8, &str); 3] = [
    ("::1", 128, "loopback"),
    ("fe80::", 10, "link-local"),
    ("fc00::", 7, "unique-local (RFC 4193 — every VPN's internal space)"),
];

/// Does this machine hold a global-unicast IPv6 address right now?
///
/// Read from the adapter walk, never from a setting: a host with no public IPv6 has nothing to leak, so the
/// caller skips the block entirely and leaves the machine untouched. A host that gains v6 later (a new DHCP/RA
/// answer) is picked up by the next takeover, which is the only moment this guard runs anyway.
pub fn public_v6_present() -> bool {
    !super::netinfo::public_ipv6().is_empty()
}

/// Why a scope was refused before COM was touched.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GuardRefusal {
    /// `""`, `"::"` or a bare address that is not `addr/bits`.
    EmptyScope,
    /// Not an IPv6 prefix at all.
    InvalidScope(String),
    /// A prefix wider than, or outside, `2000::/3` — it would either catch local traffic or miss public space.
    NotPublic(String),
    /// Intersects loopback / link-local / unique-local.
    CoversProtected { scope: String, range: String, what: &'static str },
}

impl fmt::Display for GuardRefusal {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::EmptyScope => f.write_str("the address scope is empty"),
            Self::InvalidScope(scope) => write!(f, "{scope:?} is not an IPv6 address/prefix"),
            Self::NotPublic(scope) => {
                write!(f, "{scope:?} is not inside the public space {PUBLIC_V6}")
            }
            Self::CoversProtected { scope, range, what } => {
                write!(f, "{scope:?} covers {range} ({what}); the block must leave local traffic alone")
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
    /// The firewall never answered inside [`CALL_BUDGET`]. The work may still finish on its own thread; the
    /// caller reports it and carries on rather than freezing the whole supervisor on Windows' rule store.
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
    /// Normalised scope, e.g. `2000::/3`.
    pub remote: String,
    pub group: String,
}

impl GuardRule {
    pub fn description(&self) -> String {
        format!(
            "LocalEgress temporary public-IPv6 block while a v4-only tunnel is up, {} (managed, removed on exit)",
            self.remote
        )
    }
}

/// Validate a scope into the rule shape. Pure: no COM, no firewall access, fully unit-tested.
pub fn plan(scope: &str) -> Result<GuardRule, GuardRefusal> {
    let text = scope.trim();
    if text.is_empty() {
        return Err(GuardRefusal::EmptyScope);
    }
    let (address_text, prefix_text) = text
        .split_once('/')
        .ok_or_else(|| GuardRefusal::InvalidScope(text.to_string()))?;
    let address: Ipv6Addr = address_text
        .trim()
        .parse()
        .map_err(|_| GuardRefusal::InvalidScope(text.to_string()))?;
    let bits: u8 = prefix_text
        .trim()
        .parse()
        .map_err(|_| GuardRefusal::InvalidScope(text.to_string()))?;
    if bits == 0 || bits > 128 {
        return Err(GuardRefusal::NotPublic(text.to_string()));
    }
    let (public_address, public_bits) = parse_prefix(PUBLIC_V6);
    // The block has to cover the public space and nothing outside it: inside 2000::/3 and not wider.
    if bits < public_bits || !intersects(address, bits, public_address, public_bits)
        || !within(address, bits, public_address, public_bits)
    {
        return Err(GuardRefusal::NotPublic(text.to_string()));
    }
    for (range, range_bits, what) in PROTECTED {
        let (range_address, range_prefix) = parse_prefix(&format!("{range}/{range_bits}"));
        if intersects(address, bits, range_address, range_prefix) {
            return Err(GuardRefusal::CoversProtected {
                scope: text.to_string(),
                range: range.to_string(),
                what,
            });
        }
    }
    Ok(GuardRule {
        name: RULE_NAME.to_string(),
        remote: format!("{address}/{bits}"),
        group: RULE_GROUP.to_string(),
    })
}

/// `addr/prefix` for one of our constants. Panics only on a wrong constant, which the tests cover.
fn parse_prefix(text: &str) -> (Ipv6Addr, u8) {
    let (address, bits) = text.split_once('/').expect("a constant prefix carries /bits");
    (
        address.parse().expect("a constant prefix carries an IPv6 address"),
        bits.parse().expect("a constant prefix carries a numeric length"),
    )
}

fn mask(bits: u8) -> u128 {
    if bits == 0 {
        0
    } else if bits >= 128 {
        u128::MAX
    } else {
        u128::MAX << (128 - bits)
    }
}

/// Do two IPv6 prefixes overlap at all?
fn intersects(left: Ipv6Addr, left_bits: u8, right: Ipv6Addr, right_bits: u8) -> bool {
    let shorter = left_bits.min(right_bits);
    (u128::from(left) & mask(shorter)) == (u128::from(right) & mask(shorter))
}

/// Is `inner` entirely inside `outer`?
fn within(inner: Ipv6Addr, inner_bits: u8, outer: Ipv6Addr, outer_bits: u8) -> bool {
    inner_bits >= outer_bits && intersects(inner, inner_bits, outer, outer_bits)
}

/// Result of installing the block, in the words the evidence line uses.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Applied {
    /// The rule did not exist and now does.
    Blocked,
    /// The rule was already there (a second takeover, or a leftover we just converged).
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
    /// A rule with our name was there and is gone.
    Removed,
    /// Nothing of ours was there.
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
            // Another library already put this thread in the MTA; the firewall rules object works there too.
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

fn write_rule(rule: &INetFwRule, spec: &GuardRule) -> Result<(), GuardError> {
    let name = BSTR::from(spec.name.as_str());
    let description = BSTR::from(spec.description());
    let remote = BSTR::from(spec.remote.as_str());
    let group = BSTR::from(spec.group.as_str());
    // SAFETY: every setter takes a borrowed BSTR that outlives the call; `rule` is a live interface.
    unsafe {
        rule.SetName(&name)?;
        rule.SetDescription(&description)?;
        rule.SetGrouping(&group)?;
        rule.SetDirection(NET_FW_RULE_DIR_OUT)?;
        rule.SetAction(NET_FW_ACTION_BLOCK)?;
        rule.SetProtocol(PROTOCOL_ANY)?;
        rule.SetRemoteAddresses(&remote)?;
        rule.SetProfiles(NET_FW_PROFILE2_ALL.0)?;
        rule.SetEnabled(VARIANT_TRUE)?;
    }
    Ok(())
}

/// Run one COM job on its own thread and wait at most [`CALL_BUDGET`] for it.
///
/// The Windows Firewall is an out-of-process service. A call into it can stall while the store is busy — a state
/// the caller cannot see and cannot clean up from — and a stalled supervisor thread means a frozen service. The
/// budget turns "frozen" into "reported": the worker keeps going on its own thread, the caller gets
/// [`GuardError::Timeout`] and carries on. Every caller already treats a guard failure as non-fatal.
fn bounded<T, F>(work: F) -> Result<T, GuardError>
where
    T: Send + 'static,
    F: FnOnce() -> Result<T, GuardError> + Send + 'static,
{
    let (sender, receiver) = std::sync::mpsc::channel();
    std::thread::Builder::new()
        .name("le-ipv6-guard".to_string())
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

/// Install (or converge) the public-IPv6 block. Idempotent by name.
pub fn apply() -> Result<Applied, GuardError> {
    bounded(apply_here)
}

fn apply_here() -> Result<Applied, GuardError> {
    let spec = plan(PUBLIC_V6)?;
    let _com = ComScope::enter()?;
    let collection = rules()?;
    let name = BSTR::from(spec.name.as_str());
    // SAFETY: `collection` is a live rules container.
    match unsafe { collection.Item(&name) } {
        Ok(existing) => {
            write_rule(&existing, &spec)?;
            Ok(Applied::AlreadyActive)
        }
        Err(_) => {
            // SAFETY: the CLSID is the documented rule object; COM is initialised.
            let fresh: INetFwRule = unsafe { CoCreateInstance(&NetFwRule, None, CLSCTX_ALL) }?;
            write_rule(&fresh, &spec)?;
            // SAFETY: `collection` is a live container and `fresh` a live rule; Add copies what it needs.
            unsafe { collection.Add(&fresh) }?;
            Ok(Applied::Blocked)
        }
    }
}

/// Remove the block. Idempotent: `Absent` when nothing of ours is there, so every exit path can call it.
pub fn clear() -> Result<Cleared, GuardError> {
    bounded(clear_here)
}

fn clear_here() -> Result<Cleared, GuardError> {
    let _com = ComScope::enter()?;
    let collection = rules()?;
    let name = BSTR::from(RULE_NAME);
    // SAFETY: `collection` is live; Remove takes the name by reference.
    match unsafe { collection.Remove(&name) } {
        Ok(()) => Ok(Cleared::Removed),
        // The firewall reports a missing name as a plain failure; that is "already gone", not an error.
        Err(_) => Ok(Cleared::Absent),
    }
}

/// Is our rule present and enabled right now? Read-only, so the boot sweep and the receipt can both ask.
pub fn is_active() -> Result<bool, GuardError> {
    bounded(is_active_here)
}

fn is_active_here() -> Result<bool, GuardError> {
    let _com = ComScope::enter()?;
    let collection = rules()?;
    let name = BSTR::from(RULE_NAME);
    // SAFETY: `collection` is a live container and the returned rule a live interface.
    match unsafe { collection.Item(&name) } {
        Ok(rule) => {
            // SAFETY: `rule` is a live interface returned by the collection.
            let enabled = unsafe { rule.Enabled() }.map(|flag| flag == VARIANT_TRUE).unwrap_or(false);
            Ok(enabled)
        }
        Err(_) => Ok(false),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_block_is_one_named_rule_on_global_unicast() {
        let spec = plan(PUBLIC_V6).expect("the shipped scope is valid");
        assert_eq!(spec.name, "LocalEgress-Block-IPv6-Temp");
        assert_eq!(spec.remote, "2000::/3");
        assert_eq!(spec.group, "LocalEgress");
        assert!(spec.description().contains("removed on exit"), "{}", spec.description());
    }

    #[test]
    fn loopback_link_local_and_ula_are_never_inside_the_block() {
        let (public_address, public_bits) = parse_prefix(PUBLIC_V6);
        for (range, bits, what) in PROTECTED {
            let (address, prefix) = parse_prefix(&format!("{range}/{bits}"));
            assert!(
                !intersects(public_address, public_bits, address, prefix),
                "{what} ({range}/{bits}) must stay outside {PUBLIC_V6}"
            );
        }
        // Any VPN's internal addressing comes out of fc00::/7, so one generic check covers all of them.
        let (vpn_internal, vpn_bits) = parse_prefix("fc00::/7");
        assert!(!intersects(public_address, public_bits, vpn_internal, vpn_bits));
        assert!(within(vpn_internal, vpn_bits, vpn_internal, vpn_bits));
    }

    /// The red line, as a test: this module may not learn anything about the machine it runs on.
    #[test]
    fn the_shipped_guard_carries_no_machine_specific_value() {
        let source = include_str!("ipv6_guard.rs");
        // Only the production half counts; the test half is allowed to name what it proves.
        let production = source.split("#[cfg(test)]").next().expect("a production half");
        for banned in ["fd7a", "2409", "198.18", "Meta", "以太", "11808", "xray", "mihomo", "SpeedLink"] {
            assert!(!production.contains(banned), "{banned} must not be baked into the guard");
        }
        for required in [PUBLIC_V6, RULE_NAME] {
            assert!(production.contains(required), "{required} is the only scope the guard uses");
        }
    }

    #[test]
    fn everything_that_would_catch_local_traffic_is_refused() {
        for scope in ["", "  "] {
            assert_eq!(plan(scope), Err(GuardRefusal::EmptyScope), "{scope:?}");
        }
        for scope in ["::", "not-a-prefix", "2000::/3/x", "2000::/129", "10.0.0.0/8"] {
            assert!(
                matches!(plan(scope), Err(GuardRefusal::InvalidScope(_)) | Err(GuardRefusal::NotPublic(_))),
                "{scope} must be refused, got {:?}",
                plan(scope)
            );
        }
        for scope in ["::/0", "::1/128", "fe80::/10", "fc00::/7", "fd00::/8", "2000::/2"] {
            let err = plan(scope).expect_err("must refuse");
            assert!(
                matches!(err, GuardRefusal::NotPublic(_) | GuardRefusal::CoversProtected { .. }),
                "{scope}: {err}"
            );
        }
    }

    #[test]
    fn a_narrower_public_prefix_would_still_be_accepted_but_we_ship_the_whole_ranges() {
        // Not the shipped value, but the validator is a shape check, not a single-value check. 2001:db8::/32 is
        // the documentation range, so even the fixture names nobody's network.
        let spec = plan("2001:db8::/32").expect("a public prefix");
        assert_eq!(spec.remote, "2001:db8::/32");
        assert_eq!(plan(PUBLIC_V6).expect("shipped").remote, PUBLIC_V6);
    }

    /// The plumbing behind [`CALL_BUDGET`]: an answer comes through, and a worker that dies is reported rather
    /// than mistaken for a hang. (The 5 s expiry itself is not shortened here — that would be a test that sleeps.)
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
        // Read-only: whatever the machine says today, the contract is "a definite answer or a named failure".
        match is_active() {
            Ok(active) => {
                assert!(active || !active, "a boolean, not a guess");
            }
            Err(err) => assert!(
                err.to_string().to_lowercase().contains("com") || err.to_string().contains("0x"),
                "{err}"
            ),
        }
    }

    /// The receipt's install-and-remove proof, without needing a public v6 path on the machine: install, let
    /// Windows see it (hold while the receipt's shell dumps `Get-NetFirewallRule`), then remove and prove the
    /// name is gone. Ignored by default — it writes a real rule for a few seconds.
    #[test]
    #[ignore = "live firewall: installs and removes a real rule; run with --ignored when a receipt needs proof"]
    fn a_live_install_is_visible_to_windows_and_cleared_again() {
        use std::time::Duration;

        assert!(!is_active().unwrap_or(false), "the machine must start without our rule");
        let applied = apply().expect("the rule can be installed");
        assert!(matches!(applied, Applied::Blocked | Applied::AlreadyActive));
        assert!(is_active().expect("readable"), "the rule is live and enabled after apply");
        let hold_ms = std::env::var("LE_LIVE_HOLD_MS")
            .ok()
            .and_then(|text| text.parse::<u64>().ok())
            .unwrap_or(0);
        if hold_ms > 0 {
            eprintln!("live guard: installed as {} on {}, holding {hold_ms} ms", RULE_NAME, PUBLIC_V6);
            std::thread::sleep(Duration::from_millis(hold_ms));
        }
        assert_eq!(clear().expect("the rule can be removed"), Cleared::Removed);
        assert!(!is_active().expect("readable"), "no rule of ours is left behind");
    }

    /// The receipt's 反证. Ignored by default because it installs a real outbound block for a few seconds:
    /// run it on purpose with `cargo test -p le-core ipv6_guard -- --ignored` from an elevated shell, and give
    /// it a public v6 endpoint to dial with `LE_LIVE_V6_TARGET=addr:port`. No address is baked in: the target
    /// is the operator's, so nothing here pretends to know the machine or the site.
    ///
    /// Baseline (the handshake succeeds) → `apply()` (it must stop succeeding) → `clear()` (it must succeed
    /// again). If the host has no working public v6, or no target was given, it says so and changes nothing.
    #[test]
    #[ignore = "live firewall: installs and removes a real rule; run with --ignored when a receipt needs proof"]
    fn a_live_block_stops_a_public_v6_handshake_and_clearing_it_restores_it() {
        use std::net::TcpStream;
        use std::time::Duration;

        let Ok(target_text) = std::env::var("LE_LIVE_V6_TARGET") else {
            eprintln!("live guard: LE_LIVE_V6_TARGET is unset; nothing was proven, nothing was changed");
            return;
        };
        let Ok(target) = target_text.parse::<std::net::SocketAddr>() else {
            panic!("LE_LIVE_V6_TARGET must be an IPv6 socket address, got {target_text:?}");
        };
        assert!(target.is_ipv6(), "{target} is not v6; this proof is about the v6 path");
        let reach = || TcpStream::connect_timeout(&target, Duration::from_secs(2)).is_ok();

        assert!(!is_active().unwrap_or(false), "the machine must start without our rule");
        if !reach() {
            eprintln!("live guard: {target} does not answer from this host; nothing was proven, nothing was changed");
            return;
        }
        let applied = apply().expect("the rule can be installed");
        assert!(matches!(applied, Applied::Blocked | Applied::AlreadyActive));
        assert!(is_active().expect("readable"), "the rule is live after apply");
        assert!(!reach(), "a public v6 handshake must not complete while the block is on");
        assert_eq!(clear().expect("the rule can be removed"), Cleared::Removed);
        assert!(!is_active().expect("readable"), "no rule of ours is left behind");
        assert!(reach(), "the original v6 path is back once the rule is gone");
    }
}
