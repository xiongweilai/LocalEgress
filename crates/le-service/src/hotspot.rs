//! Hotspot compatibility mode: while a Windows Mobile Hotspot is up, the TUN is yielded.
//!
//! Contract §5 (`hotspot_compat`) and §7 (the phone-facing proxy + its firewall rule). Windows ICS and
//! mihomo's `auto-route` cannot both forward `DIRECT` on this host: with the soft AP up, a TUN default route
//! sends every direct dial into a tunnel whose own dial then leaves through `192.168.137.1`, which has no
//! gateway. The shipped build's answer — and this one — is to switch the tunnel off for as long as the AP
//! exists and give the phone an explicit mixed-port proxy on the hotspot address instead.
//!
//! The decision is a debounce, not a reaction. A single sample is never trusted: Wi-Fi Direct adapters
//! appear and disappear for a second at a time while the hotspot is being brought up, and flipping the
//! tunnel on every blip would drop every connection on the machine several times a minute.
//!
//! * enter after [`ENTER_TICKS`] consecutive samples with the AP present,
//! * leave after [`EXIT_TICKS`] consecutive samples without it,
//! * and never bind `0.0.0.0`: the phone proxy listens on the hotspot address or not at all.
//!
//! Applying an action is separate from deciding it ([`engage`] / [`disengage`]), so the transition table is
//! testable without a controller, a firewall or an adapter.

use std::fmt;
use std::net::{Ipv4Addr, SocketAddr, TcpStream};
use std::time::{Duration, Instant};

use le_core::controller::{ControllerClient, Expectation};
use le_core::win::adapter::AdapterInfo;
use le_core::win::firewall::{ensure_hotspot_rules, remove_hotspot_rules, FirewallError};

/// Consecutive ticks with the AP present before the tunnel is yielded (2 × the 2 s heartbeat).
pub const ENTER_TICKS: u32 = 2;
/// Consecutive ticks without it before the tunnel comes back (5 × 2 s — long enough to survive a restart
/// of the hotspot, short enough that a phone that really went away is not followed for minutes).
pub const EXIT_TICKS: u32 = 5;
/// How long one TCP connect is given while proving the proxy is listening.
pub const PROBE_TIMEOUT: Duration = Duration::from_millis(700);
/// `engage` retries the listener probe this many times: mihomo binds a moment after the PATCH returns.
pub const PROBE_ATTEMPTS: u32 = 10;
pub const PROBE_INTERVAL: Duration = Duration::from_millis(200);

/// The phone-facing proxy: which address it listens on, on which port, and who may reach it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Binding {
    pub bind_ip: Ipv4Addr,
    pub port: u16,
    /// The firewall remote scope, e.g. `192.168.137.0/24`.
    pub cidr: String,
}

impl Binding {
    /// `None` for anything that would expose the proxy to a network it does not belong to.
    pub fn new(bind_ip: Ipv4Addr, port: u16, prefix_len: u8) -> Option<Self> {
        if bind_ip.is_unspecified() || bind_ip.is_loopback() || port == 0 {
            return None;
        }
        let prefix = prefix_len.clamp(8, 30);
        let mask: u32 = u32::MAX << (32 - u32::from(prefix));
        let network = Ipv4Addr::from(u32::from(bind_ip) & mask);
        Some(Self {
            bind_ip,
            port,
            cidr: format!("{network}/{prefix}"),
        })
    }

    /// `192.168.137.1:8899`, the string `status.json` publishes.
    pub fn endpoint(&self) -> String {
        format!("{}:{}", self.bind_ip, self.port)
    }
}

impl fmt::Display for Binding {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{} (firewall scope {})", self.endpoint(), self.cidr)
    }
}

/// The binding an adapter implies, or `None` when the adapter is not the soft AP.
pub fn derive(adapter: &AdapterInfo, port: u16) -> Option<Binding> {
    if !adapter.is_hotspot() {
        return None;
    }
    Binding::new(adapter.ipv4?, port, adapter.prefix_len)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Phase {
    /// No AP seen (or only for fewer than [`ENTER_TICKS`] ticks).
    Idle,
    /// A PATCH is in flight, or it failed and has to be retried.
    Entering,
    /// The tunnel is off and the phone proxy is up.
    Active,
    /// A PATCH back is in flight, or it failed and has to be retried.
    Exiting,
}

/// What the caller has to do this tick.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Action {
    None,
    Enter(Binding),
    Exit { port: u16 },
}

/// The debounce. Pure: no adapter lookup, no controller, no clock.
#[derive(Debug, Clone)]
pub struct Machine {
    phase: Phase,
    seen: u32,
    missing: u32,
    /// The binding currently in force. Survives a failed `Exit` so the retry knows what to undo.
    active: Option<Binding>,
    /// The binding a pending `Enter` is trying to establish.
    pending: Option<Binding>,
    enter_ticks: u32,
    exit_ticks: u32,
}

impl Default for Machine {
    fn default() -> Self {
        Self::new()
    }
}

impl Machine {
    pub fn new() -> Self {
        Self {
            phase: Phase::Idle,
            seen: 0,
            missing: 0,
            active: None,
            pending: None,
            enter_ticks: ENTER_TICKS,
            exit_ticks: EXIT_TICKS,
        }
    }

    /// For tests that cannot afford to wait five ticks.
    #[cfg(test)]
    pub fn with_thresholds(enter_ticks: u32, exit_ticks: u32) -> Self {
        let mut machine = Self::new();
        machine.enter_ticks = enter_ticks.max(1);
        machine.exit_ticks = exit_ticks.max(1);
        machine
    }

    pub fn phase(&self) -> Phase {
        self.phase
    }

    pub fn active(&self) -> Option<&Binding> {
        self.active.as_ref()
    }

    #[cfg(test)]
    pub fn seen(&self) -> u32 {
        self.seen
    }

    #[cfg(test)]
    pub fn missing(&self) -> u32 {
        self.missing
    }

    /// One heartbeat: hand in what the adapter table says and whether the feature is enabled.
    pub fn observe(&mut self, observed: Option<Binding>, enabled: bool) -> Action {
        // An action that was handed out has to be settled first; a second one would race the first.
        if matches!(self.phase, Phase::Entering | Phase::Exiting) {
            return Action::None;
        }

        if !enabled {
            // Turning the knob off is a user decision, not a blip: it takes effect on the next tick.
            if let Some(active) = self.active.clone() {
                self.phase = Phase::Exiting;
                return Action::Exit { port: active.port };
            }
            self.reset();
            return Action::None;
        }

        match observed {
            Some(binding) => {
                self.missing = 0;
                if let Some(active) = self.active.clone() {
                    if active == binding {
                        return Action::None;
                    }
                    // The AP came back on a different address: undo the old binding before establishing the
                    // new one, or the old firewall rule and the old listener stay behind.
                    self.phase = Phase::Exiting;
                    return Action::Exit { port: active.port };
                }
                self.seen += 1;
                if self.seen >= self.enter_ticks {
                    self.phase = Phase::Entering;
                    self.pending = Some(binding.clone());
                    return Action::Enter(binding);
                }
                Action::None
            }
            None => {
                self.seen = 0;
                if let Some(active) = self.active.clone() {
                    self.missing += 1;
                    if self.missing >= self.exit_ticks {
                        self.phase = Phase::Exiting;
                        return Action::Exit { port: active.port };
                    }
                }
                Action::None
            }
        }
    }

    /// Called after the action returned by [`observe`] has been applied (or failed).
    pub fn settled(&mut self, ok: bool) {
        match self.phase {
            Phase::Entering => {
                if ok {
                    self.phase = Phase::Active;
                    self.active = self.pending.take();
                    self.seen = 0;
                    self.missing = 0;
                } else {
                    // Back to Idle with the counter cleared: retrying immediately would hammer a controller
                    // that is already unhappy, and the debounce is exactly what should apply again.
                    self.phase = Phase::Idle;
                    self.active = None;
                    self.pending = None;
                    self.seen = 0;
                    self.missing = 0;
                }
            }
            Phase::Exiting => {
                if ok {
                    self.phase = Phase::Idle;
                    self.active = None;
                    self.pending = None;
                    self.seen = 0;
                    self.missing = 0;
                } else {
                    // Stay active so the next tick asks for the same exit again instead of forgetting it.
                    self.phase = if self.active.is_some() { Phase::Active } else { Phase::Idle };
                }
            }
            _ => {}
        }
    }

    /// Forget everything, e.g. at shutdown after the exit has been applied.
    pub fn reset(&mut self) {
        self.phase = Phase::Idle;
        self.active = None;
        self.pending = None;
        self.seen = 0;
        self.missing = 0;
    }
}

// ---------------------------------------------------------------------------
// Applying an action
// ---------------------------------------------------------------------------

/// Point the core at the hotspot address and open the narrow firewall rule.
///
/// Order matters: the controller first (the listener has to exist before a client is told where it is), then
/// the firewall, then a real TCP connect. Each step can fail on its own and says which one did.
pub fn engage(client: &ControllerClient, binding: &Binding) -> Result<(), String> {
    let bind = binding.bind_ip.to_string();
    let patch = serde_json::json!({
        "tun": { "enable": false },
        "allow-lan": true,
        "bind-address": bind,
        "mixed-port": binding.port,
    });
    let expect = [
        Expectation::new("tun.enable", serde_json::json!(false)),
        Expectation::new("allow-lan", serde_json::json!(true)),
        Expectation::new("bind-address", serde_json::json!(bind)),
        Expectation::new("mixed-port", serde_json::json!(binding.port)),
    ];
    // `204` is not success: `patch_configs` returns only after `GET /configs` matches every expectation.
    client
        .patch_configs(&patch, &expect)
        .map_err(|err| format!("controller refused the hotspot patch: {err}"))?;

    ensure_hotspot_rules(&bind, binding.port, &binding.cidr)
        .map_err(|err: FirewallError| format!("firewall rule for port {} failed: {err}", binding.port))?;

    let mut last = String::from("no attempt");
    for attempt in 0..PROBE_ATTEMPTS {
        match probe_listener(binding.bind_ip, binding.port, PROBE_TIMEOUT) {
            Ok(elapsed) => {
                let _ = elapsed;
                return Ok(());
            }
            Err(err) => last = err,
        }
        if attempt + 1 < PROBE_ATTEMPTS {
            std::thread::sleep(PROBE_INTERVAL);
        }
    }
    Err(format!(
        "the core accepted the patch but nothing is listening on {}: {last}",
        binding.endpoint()
    ))
}

/// Give the tunnel back and close the phone proxy.
pub fn disengage(client: &ControllerClient, port: u16) -> Result<(), String> {
    let patch = serde_json::json!({
        "tun": { "enable": true },
        "allow-lan": false,
        "mixed-port": 0,
        "bind-address": "127.0.0.1",
    });
    let expect = [
        Expectation::new("tun.enable", serde_json::json!(true)),
        Expectation::new("allow-lan", serde_json::json!(false)),
        Expectation::new("mixed-port", serde_json::json!(0)),
        Expectation::new("bind-address", serde_json::json!("127.0.0.1")),
    ];
    client
        .patch_configs(&patch, &expect)
        .map_err(|err| format!("controller refused to restore the tunnel: {err}"))?;

    // A rule that is already gone is the state we wanted, so a missing rule is not an error here.
    match remove_hotspot_rules(port) {
        Ok(_) => Ok(()),
        Err(err) => Err(format!("removing firewall rule for port {port} failed: {err}")),
    }
}

/// Prove the phone proxy really accepts a TCP connection, and report how long connecting took.
pub fn probe_listener(ip: Ipv4Addr, port: u16, timeout: Duration) -> Result<Duration, String> {
    if port == 0 {
        return Err("port 0 cannot be probed".to_string());
    }
    let address = SocketAddr::from((ip, port));
    let started = Instant::now();
    match TcpStream::connect_timeout(&address, timeout) {
        Ok(stream) => {
            let elapsed = started.elapsed();
            drop(stream);
            Ok(elapsed)
        }
        Err(err) => Err(format!("{address}: {err}")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn binding(ip: &str, port: u16) -> Binding {
        Binding::new(ip.parse().expect("ip"), port, 24).expect("valid binding")
    }

    fn adapter(ip: &str, prefix: u8) -> AdapterInfo {
        AdapterInfo {
            name: "Local Area Connection* 10".to_string(),
            description: "Microsoft Wi-Fi Direct Virtual Adapter".to_string(),
            guid: "{AAAAAAAA-0000-0000-0000-000000000027}".to_string(),
            if_index: 27,
            is_up: true,
            is_wireless: true,
            ipv4: Some(ip.parse().expect("ip")),
            prefix_len: prefix,
            gateway: None,
        }
    }

    #[test]
    fn the_phone_proxy_never_binds_every_interface() {
        assert!(Binding::new(Ipv4Addr::UNSPECIFIED, 8899, 24).is_none());
        assert!(Binding::new(Ipv4Addr::new(127, 0, 0, 1), 8899, 24).is_none());
        assert!(Binding::new(Ipv4Addr::new(192, 168, 137, 1), 0, 24).is_none());
        let ok = Binding::new(Ipv4Addr::new(192, 168, 137, 1), 8899, 24).expect("valid");
        assert_eq!(ok.endpoint(), "192.168.137.1:8899");
        assert_eq!(ok.cidr, "192.168.137.0/24");
    }

    #[test]
    fn only_the_soft_ap_gives_a_binding() {
        let ap = derive(&adapter("192.168.137.1", 24), 8899).expect("hotspot adapter");
        assert_eq!(ap.bind_ip, Ipv4Addr::new(192, 168, 137, 1));
        assert_eq!(ap.cidr, "192.168.137.0/24");

        assert!(derive(&adapter("192.168.77.20", 24), 8899).is_none(), "the LAN NIC is not the hotspot");
        let mut no_ip = adapter("192.168.137.1", 24);
        no_ip.ipv4 = None;
        assert!(derive(&no_ip, 8899).is_none());
    }

    #[test]
    fn one_tick_of_hotspot_is_not_enough() {
        let mut machine = Machine::new();
        let ap = binding("192.168.137.1", 8899);
        assert_eq!(machine.observe(Some(ap.clone()), true), Action::None);
        assert_eq!(machine.phase(), Phase::Idle);
        assert_eq!(machine.observe(Some(ap.clone()), true), Action::Enter(ap));
        assert_eq!(machine.phase(), Phase::Entering);
        // Nothing else is handed out until the first action is settled.
        assert_eq!(machine.observe(Some(binding("192.168.137.1", 8899)), true), Action::None);
        machine.settled(true);
        assert_eq!(machine.phase(), Phase::Active);
    }

    #[test]
    fn a_failed_engage_goes_back_to_idle_and_re_applies_the_debounce() {
        let mut machine = Machine::new();
        let ap = binding("192.168.137.1", 8899);
        machine.observe(Some(ap.clone()), true);
        assert!(matches!(machine.observe(Some(ap.clone()), true), Action::Enter(_)));
        machine.settled(false);
        assert_eq!(machine.phase(), Phase::Idle);
        assert!(machine.active().is_none());
        assert_eq!(machine.seen(), 0);
        // The next tick starts counting from zero again.
        assert_eq!(machine.observe(Some(ap.clone()), true), Action::None);
        assert!(matches!(machine.observe(Some(ap), true), Action::Enter(_)));
    }

    #[test]
    fn leaving_needs_five_quiet_ticks() {
        let mut machine = Machine::new();
        let ap = binding("192.168.137.1", 8899);
        machine.observe(Some(ap.clone()), true);
        machine.observe(Some(ap), true);
        machine.settled(true);

        for tick in 1..EXIT_TICKS {
            assert_eq!(machine.observe(None, true), Action::None, "tick {tick}");
            assert_eq!(machine.phase(), Phase::Active);
        }
        assert_eq!(machine.observe(None, true), Action::Exit { port: 8899 });
        assert_eq!(machine.phase(), Phase::Exiting);
        machine.settled(true);
        assert_eq!(machine.phase(), Phase::Idle);
        assert!(machine.active().is_none());
    }

    #[test]
    fn one_hotspot_blip_does_not_drop_the_tunnel() {
        let mut machine = Machine::new();
        let ap = binding("192.168.137.1", 8899);
        machine.observe(Some(ap.clone()), true);
        machine.observe(Some(ap.clone()), true);
        machine.settled(true);

        machine.observe(None, true);
        machine.observe(None, true);
        // The AP is back: the quiet counter must reset, or a flapping adapter would still exit later.
        assert_eq!(machine.observe(Some(ap), true), Action::None);
        assert_eq!(machine.missing(), 0);
        for _ in 0..4 {
            machine.observe(None, true);
        }
        assert_eq!(machine.phase(), Phase::Active, "four quiet ticks are not five");
    }

    #[test]
    fn switching_the_feature_off_exits_immediately() {
        let mut machine = Machine::new();
        let ap = binding("192.168.137.1", 8899);
        machine.observe(Some(ap.clone()), true);
        machine.observe(Some(ap), true);
        machine.settled(true);

        assert_eq!(machine.observe(None, false), Action::Exit { port: 8899 });
        machine.settled(true);
        assert_eq!(machine.phase(), Phase::Idle);

        // And it stays off even while the AP is still there.
        for _ in 0..5 {
            assert_eq!(machine.observe(Some(binding("192.168.137.1", 8899)), false), Action::None);
        }
        assert_eq!(machine.phase(), Phase::Idle);
    }

    #[test]
    fn a_failed_exit_is_retried_instead_of_forgotten() {
        let mut machine = Machine::new();
        let ap = binding("192.168.137.1", 8899);
        machine.observe(Some(ap.clone()), true);
        machine.observe(Some(ap), true);
        machine.settled(true);

        for _ in 0..EXIT_TICKS - 1 {
            machine.observe(None, true);
        }
        assert_eq!(machine.observe(None, true), Action::Exit { port: 8899 });
        machine.settled(false);
        assert_eq!(machine.phase(), Phase::Active, "the tunnel is still off, so the state says so");
        assert_eq!(machine.active().map(|b| b.port), Some(8899));
        // Next tick asks again rather than pretending the exit happened.
        assert_eq!(machine.observe(None, true), Action::Exit { port: 8899 });
        machine.settled(true);
        assert_eq!(machine.phase(), Phase::Idle);
    }

    #[test]
    fn a_new_binding_undoes_the_old_one_first() {
        let mut machine = Machine::new();
        let first = binding("192.168.137.1", 8899);
        machine.observe(Some(first), true);
        machine.observe(Some(binding("192.168.137.1", 8899)), true);
        machine.settled(true);

        let moved = binding("192.168.137.2", 8899);
        assert_eq!(machine.observe(Some(moved.clone()), true), Action::Exit { port: 8899 });
        machine.settled(true);
        assert_eq!(machine.phase(), Phase::Idle);
        // The new binding still has to pass the debounce.
        assert_eq!(machine.observe(Some(moved.clone()), true), Action::None);
        assert_eq!(machine.observe(Some(moved), true), Action::Enter(binding("192.168.137.2", 8899)));
    }

    #[test]
    fn the_thresholds_are_the_only_thing_that_decides() {
        let mut machine = Machine::with_thresholds(1, 2);
        let ap = binding("192.168.137.1", 8899);
        assert!(matches!(machine.observe(Some(ap), true), Action::Enter(_)));
        machine.settled(true);
        assert_eq!(machine.observe(None, true), Action::None);
        assert_eq!(machine.observe(None, true), Action::Exit { port: 8899 });
    }

    #[test]
    fn a_listener_that_really_exists_is_probed_successfully() {
        let listener = std::net::TcpListener::bind(("127.0.0.1", 0)).expect("bind");
        let port = listener.local_addr().expect("addr").port();
        let elapsed = probe_listener(Ipv4Addr::new(127, 0, 0, 1), port, Duration::from_millis(500))
            .expect("a listening socket answers");
        assert!(elapsed < Duration::from_millis(500));
        drop(listener);

        let err = probe_listener(Ipv4Addr::new(127, 0, 0, 1), port, Duration::from_millis(200))
            .expect_err("a closed port must not be reported as listening");
        assert!(err.contains("127.0.0.1"), "{err}");
        assert!(probe_listener(Ipv4Addr::new(127, 0, 0, 1), 0, Duration::from_millis(10)).is_err());
    }
}
