//! `data\state.json` (the takeover journal) and `data\recovery-request.json` (the recovery drop file).
//!
//! Contract: `docs\contract-spec.md` §3. Rule 5 of the invariants is encoded here in the shape of the
//! data: every mutation is journalled *before* it is applied, so the record carries "was present" /
//! "may have been added" pairs instead of an after-the-fact summary.

use serde::{Deserialize, Serialize};

/// Identity of a process the lease started. Contract §3: never the PID alone.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct ProcessIdentity {
    pub process_id: u32,
    /// `Process.StartTime.ToUniversalTime().Ticks`
    pub process_start_utc_ticks: u64,
    pub process_path: String,
}

impl ProcessIdentity {
    pub fn new(process_id: u32, process_start_utc_ticks: u64, process_path: impl Into<String>) -> Self {
        Self {
            process_id,
            process_start_utc_ticks,
            process_path: process_path.into(),
        }
    }

    /// A journal with `processId == 0` never owned a process.
    pub fn is_empty(&self) -> bool {
        self.process_id == 0 || self.process_start_utc_ticks == 0
    }

    pub fn matches(&self, other: &ProcessIdentity) -> bool {
        !self.is_empty()
            && self.process_id == other.process_id
            && self.process_start_utc_ticks == other.process_start_utc_ticks
            && self.process_path.eq_ignore_ascii_case(&other.process_path)
    }
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct StateJournal {
    pub version: u32,
    pub lease_id: String,
    pub phase: String,
    pub started_at: String,
    pub completed_at: String,
    pub gateway: String,
    pub adapter: String,
    pub interface_index: u32,
    pub route_was_present: bool,
    pub route_may_have_been_added: bool,
    /// Shape is owned by the C# implementation; kept verbatim so nothing is lost on a round trip.
    pub legacy_route_journal: Option<serde_json::Value>,
    pub route_baseline: Vec<serde_json::Value>,
    pub owned_routes: Vec<serde_json::Value>,
    pub process_planned: Option<ProcessIdentity>,
    pub process_attempted_at: String,
    pub process_id: u32,
    pub process_start_utc_ticks: u64,
    pub process_path: String,
    pub ipv6_known: bool,
    pub ipv6_was_enabled: bool,
    pub ipv6_change_planned: bool,
    pub ipv6_changed: bool,
}

impl StateJournal {
    pub fn from_json(text: &str) -> Result<Self, serde_json::Error> {
        serde_json::from_str(text)
    }

    /// The process this journal owns, if any.
    pub fn process_identity(&self) -> ProcessIdentity {
        ProcessIdentity::new(self.process_id, self.process_start_utc_ticks, self.process_path.clone())
    }

    /// A journal that recorded nothing worth recovering: no lease, no adapter, no routes, no process.
    pub fn is_empty(&self) -> bool {
        self.lease_id.is_empty()
            && self.adapter.is_empty()
            && self.owned_routes.is_empty()
            && self.process_identity().is_empty()
    }

    /// Contract §3: a route the lease did not add must not be removed, even when it looks like ours.
    pub fn may_remove_route(&self, gateway: &str) -> bool {
        self.route_may_have_been_added && !self.route_was_present && self.gateway == gateway
    }
}

/// `data\recovery-request.json` — a drop file. Any component may create it; only the service consumes it,
/// and it never names a resource, so it cannot be used to delete anything (contract §3).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct RecoveryRequest {
    pub requested_at: String,
    pub requested_by: String,
}

impl RecoveryRequest {
    pub fn from_json(text: &str) -> Result<Self, serde_json::Error> {
        serde_json::from_str(text)
    }
}

/// j4.8's answer to a strong-kill offer: the window's one and only way to consent.
///
/// `decision` is `approved` (remove the named device), `rejected` (this device + leak fingerprint is not to be
/// offered again this session) or `restore` (undo the last kill). `device` is the PnP instance id the offer
/// named — an approved request that names any other device is refused, so a stale window cannot steer the
/// removal at something the service never classified.
///
/// I1 adds one window-only word on the same channel: `reoffer` clears the session-only refusal for the
/// current device + leak so the service's ordinary gate decides again (cooling and the hourly cap still apply).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct KillRequest {
    pub decision: String,
    pub device: String,
    pub device_name: String,
    pub requested_at: String,
    pub requested_by: String,
    pub note: String,
}

impl KillRequest {
    pub fn from_json(text: &str) -> Result<Self, serde_json::Error> {
        serde_json::from_str(text)
    }

    pub fn decision_word(&self) -> &str {
        self.decision.trim()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE: &str = r#"{
        "version": 2,
        "leaseId": "ff38a11cbfe245f4a77b5ffcb1f2d4ec",
        "phase": "ACTIVE",
        "startedAt": "2026-12-20 18:52:40",
        "completedAt": "",
        "gateway": "10.20.30.1",
        "adapter": "Meta",
        "interfaceIndex": 5,
        "routeWasPresent": false,
        "routeMayHaveBeenAdded": true,
        "legacyRouteJournal": {"gateway": "10.20.30.1", "deleted": true},
        "routeBaseline": [{"destination": "0.0.0.0/0", "nextHop": "10.20.30.1"}],
        "ownedRoutes": [],
        "processPlanned": {"processId": 4321, "processStartUtcTicks": 638700000000000000, "processPath": "C:\\x\\mihomo.exe"},
        "processAttemptedAt": "2026-12-20 18:52:41",
        "processId": 4321,
        "processStartUtcTicks": 638700000000000000,
        "processPath": "C:\\x\\mihomo.exe",
        "ipv6Known": true,
        "ipv6WasEnabled": false,
        "ipv6ChangePlanned": false,
        "ipv6Changed": false
    }"#;

    #[test]
    fn parses_the_journal_with_camel_case_keys() {
        let j = StateJournal::from_json(SAMPLE).expect("parse");
        assert_eq!(j.version, 2);
        assert_eq!(j.interface_index, 5);
        assert!(j.route_may_have_been_added);
        assert!(!j.route_was_present);
        assert!(j.may_remove_route("10.20.30.1"));
        assert!(!j.may_remove_route("10.0.0.1"), "different gateway is never ours");
        assert_eq!(j.route_baseline.len(), 1);
        assert!(j.legacy_route_journal.is_some());
        assert!(!j.is_empty());

        let identity = j.process_identity();
        assert_eq!(identity.process_id, 4321);
        assert!(!identity.is_empty());
        assert!(identity.matches(&j.process_planned.clone().expect("planned")));
    }

    #[test]
    fn route_that_was_already_present_is_never_removed() {
        let mut j = StateJournal::from_json(SAMPLE).expect("parse");
        j.route_was_present = true;
        assert!(!j.may_remove_route("10.20.30.1"));
    }

    #[test]
    fn empty_journal_is_recognised() {
        let j = StateJournal::from_json("{}").expect("empty");
        assert_eq!(j, StateJournal::default());
        assert!(j.is_empty());
        assert!(j.process_identity().is_empty());
        assert!(!j.may_remove_route(""));
    }

    #[test]
    fn process_identity_needs_pid_start_time_and_path() {
        let a = ProcessIdentity::new(1, 2, r"C:\a.exe");
        assert!(a.matches(&ProcessIdentity::new(1, 2, r"c:\A.EXE")), "path compare is case-insensitive");
        assert!(!a.matches(&ProcessIdentity::new(1, 3, r"C:\a.exe")), "start time differs");
        assert!(!a.matches(&ProcessIdentity::new(9, 2, r"C:\a.exe")), "pid differs");
        assert!(!a.matches(&ProcessIdentity::new(1, 2, r"C:\b.exe")), "path differs");
        assert!(!ProcessIdentity::default().matches(&a), "empty never matches");
    }

    #[test]
    fn recovery_request_round_trips() {
        let r = RecoveryRequest::from_json(r#"{"requestedAt":"2026-12-20 19:00:00","requestedBy":"gui"}"#)
            .expect("parse");
        assert_eq!(r.requested_by, "gui");
        assert_eq!(r.requested_at, "2026-12-20 19:00:00");
        let text = serde_json::to_string(&r).expect("serialize");
        assert!(text.contains("\"requestedBy\""));
        assert_eq!(RecoveryRequest::from_json(&text).expect("round trip"), r);
    }
}
