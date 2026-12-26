//! `data\status.json` — the service snapshot, rewritten about once per second.
//!
//! Contract: `docs\contract-spec.md` §3. Readers must tolerate a missing or half-written file and must
//! never write it. Every field is defaulted, so a snapshot written by an older build (or a partially
//! written file that still parsed) never fails to load — it just reads as "unknown/false".

use serde::{Deserialize, Serialize};

use crate::state_model::SnapshotProvenance;

/// `leaseOwner` is always this string while the service holds the machine-wide lease.
pub const LEASE_OWNER: &str = "LocalEgress service";

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct StatusSnapshot {
    /// Local timestamp of the snapshot.
    pub time: String,
    /// Upstream TCP reachable.
    pub upstream: bool,
    /// TUN adapter present. Forced `false` in hotspot mode by design, not a fault.
    pub adapter: bool,
    /// End-to-end TUN health probe; `false` in hotspot mode by design.
    pub health: bool,
    /// WinINET `ProxyEnable`.
    pub proxy_enable: i64,
    /// WinINET `ProxyServer`.
    pub proxy_server: String,
    /// Running core PID, 0 when none.
    pub mihomo_pid: u32,
    pub preset: String,
    /// Service state word (`running`, `recovery-required`, ...).
    pub service: String,
    pub last_error: String,
    pub active_upstream: String,
    pub conflicts: Vec<String>,
    /// Loopback controller reachable.
    pub controller: bool,
    pub hotspot_compat: bool,
    pub hotspot_adapter: String,
    /// `"<hotspot-ip>:<port>"` while the phone listener is open, empty otherwise.
    pub hotspot_proxy: String,
    /// Adapter the core is pinned to; empty means auto-detect.
    pub outbound_interface: String,
    /// Identity of the current service lease; empty when none.
    pub lease_id: String,
    /// `ACTIVE`, `RECOVERY_REQUIRED`, ...
    pub lease_phase: String,
    pub lease_owner: String,
    pub recovery_blocked: bool,
    pub recovery_blocked_reason: String,
    pub recovery_requested_at: String,
    /// Upstream auto-follow state: `idle`, `following`, `followed`, `follow-failed`.
    pub follow_state: String,
    /// `kind host:port` the follow most recently targeted, empty when none.
    pub follow_target: String,
    /// Human/error detail for the last follow attempt, empty when idle.
    pub follow_message: String,
    /// Ownership markers for async results. Absent on legacy snapshots; defaults to a legacy
    /// provenance so old files keep parsing and the UI is not blocked by a missing marker.
    #[serde(default)]
    pub provenance: SnapshotProvenance,
}

impl StatusSnapshot {
    pub fn from_json(text: &str) -> Result<Self, serde_json::Error> {
        serde_json::from_str(text)
    }

    /// True when the service holds a machine-wide lease (contract §3).
    pub fn lease_active(&self) -> bool {
        self.lease_phase.eq_ignore_ascii_case("active") && !self.lease_id.is_empty()
    }

    /// True when recovery is refused because unknown system state exists. Callers must surface
    /// `recovery_blocked_reason` verbatim instead of inventing one.
    pub fn recovery_is_blocked(&self) -> bool {
        self.recovery_blocked
    }

    /// Provenance ownership markers for this snapshot; legacy snapshots report an empty marker set.
    pub fn provenance(&self) -> &SnapshotProvenance {
        &self.provenance
    }

    /// `hotspotProxy` as `(ip, port)`, `None` when the phone listener is closed.
    pub fn hotspot_proxy_endpoint(&self) -> Option<(&str, u16)> {
        let (ip, port) = self.hotspot_proxy.rsplit_once(':')?;
        let port: u16 = port.parse().ok()?;
        if ip.is_empty() || port == 0 {
            return None;
        }
        Some((ip, port))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE: &str = r#"{
        "time": "2026-12-20 18:55:17",
        "upstream": true,
        "adapter": true,
        "health": true,
        "proxyEnable": 1,
        "proxyServer": "127.0.0.1:7890",
        "mihomoPid": 4321,
        "preset": "cn-direct",
        "service": "running",
        "lastError": "",
        "activeUpstream": "127.0.0.1:11808",
        "conflicts": [],
        "controller": true,
        "hotspotCompat": false,
        "hotspotAdapter": "",
        "hotspotProxy": "",
        "outboundInterface": "Ethernet",
        "leaseId": "ff38a11cbfe245f4a77b5ffcb1f2d4ec",
        "leasePhase": "ACTIVE",
        "leaseOwner": "LocalEgress service",
        "recoveryBlocked": false,
        "recoveryBlockedReason": "",
        "recoveryRequestedAt": ""
    }"#;

    #[test]
    fn parses_a_full_snapshot_with_camel_case_keys() {
        let s = StatusSnapshot::from_json(SAMPLE).expect("parse");
        assert!(s.health);
        assert_eq!(s.mihomo_pid, 4321);
        assert_eq!(s.lease_id, "ff38a11cbfe245f4a77b5ffcb1f2d4ec");
        assert_eq!(s.lease_phase, "ACTIVE");
        assert_eq!(s.lease_owner, LEASE_OWNER);
        assert!(s.lease_active());
        assert!(!s.recovery_is_blocked());
        assert!(s.hotspot_proxy_endpoint().is_none());
    }

    #[test]
    fn empty_and_partial_files_load_with_defaults() {
        let empty = StatusSnapshot::from_json("{}").expect("empty object");
        assert_eq!(empty, StatusSnapshot::default());
        assert!(!empty.lease_active());

        let partial = StatusSnapshot::from_json(r#"{"health": true, "hotspotProxy": "192.168.137.1:8899"}"#)
            .expect("partial");
        assert!(partial.health);
        assert!(!partial.upstream);
        assert_eq!(partial.lease_id, "");
        assert_eq!(partial.hotspot_proxy_endpoint(), Some(("192.168.137.1", 8899)));
    }

    #[test]
    fn unknown_fields_are_ignored() {
        let text = r#"{"health": true, "futureField": {"nested": 1}, "anotherOne": [1,2]}"#;
        let s = StatusSnapshot::from_json(text).expect("tolerant");
        assert!(s.health);
    }

    #[test]
    fn serialises_back_with_camel_case_keys() {
        let s = StatusSnapshot::from_json(SAMPLE).expect("parse");
        let text = serde_json::to_string(&s).expect("serialize");
        for key in [
            "\"leaseId\"",
            "\"leasePhase\"",
            "\"leaseOwner\"",
            "\"recoveryBlocked\"",
            "\"recoveryBlockedReason\"",
            "\"recoveryRequestedAt\"",
            "\"hotspotProxy\"",
            "\"outboundInterface\"",
            "\"mihomoPid\"",
            "\"proxyEnable\"",
        ] {
            assert!(text.contains(key), "missing {key} in {text}");
        }
        assert_eq!(StatusSnapshot::from_json(&text).expect("round trip"), s);
    }

    #[test]
    fn legacy_snapshot_gets_empty_provenance() {
        let s = StatusSnapshot::from_json(SAMPLE).expect("parse");
        assert!(s.provenance().is_legacy());
    }

    #[test]
    fn provenance_round_trips_with_defaults() {
        let text = r#"{"provenance":{"generation":3,"attemptToken":"a7","targetId":"upstream","producedAt":"2026-12-27 05:00:00"}}"#;
        let s = StatusSnapshot::from_json(text).expect("parse");
        assert_eq!(s.provenance().generation, 3);
        assert_eq!(s.provenance().attempt_token, "a7");
        let back = serde_json::to_string(&s).expect("serialize");
        assert!(back.contains("attemptToken"));
        assert!(back.contains("targetId"));
    }

    #[test]
    fn recovery_blocked_is_visible_verbatim() {
        let text = r#"{"service":"recovery-required","leasePhase":"RECOVERY_REQUIRED","recoveryBlocked":true,"recoveryBlockedReason":"unknown route on Meta"}"#;
        let s = StatusSnapshot::from_json(text).expect("parse");
        assert!(s.recovery_is_blocked());
        assert_eq!(s.recovery_blocked_reason, "unknown route on Meta");
        assert!(!s.lease_active());
    }
}
