//! Typed state model for the service snapshot.
//!
//! The snapshot on disk keeps its legacy string words for compatibility; this module turns those
//! words into typed enums with explicit classification (active / transitional / terminal / needs
//! intervention), plus provenance ownership for async results and the command-receipt and error
//! severity vocabularies shared by core, service and GUI.
//!
//! Pure logic only: no process, no file, no Win32 call. Every classification decision here has a
//! unit test so a UI can render a state without re-deriving the business rule.

use serde::{Deserialize, Serialize};

/// Whole-service state. Mirrors the legacy `service` snapshot word; unknown words read as
/// [`ServiceState::Unknown`] instead of being treated as healthy.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ServiceState {
    /// No snapshot, legacy snapshot, or an unrecognised word.
    Unknown,
    /// Core/lease coming up; not carrying traffic yet.
    Starting,
    /// Service owns the lease and the core answered the controller.
    Running,
    /// Core exited or recovery was requested; user intervention may be needed.
    RecoveryRequired,
    /// Recovery refused because unknown system state exists.
    Blocked,
    /// Service deliberately stopped; terminal.
    Stopped,
}

impl ServiceState {
    /// Parse a legacy snapshot word. Matching is case-insensitive and trims surrounding space.
    pub fn parse(raw: &str) -> Self {
        match raw.trim().to_ascii_lowercase().as_str() {
            "running" => Self::Running,
            "starting" => Self::Starting,
            "recovery-required" => Self::RecoveryRequired,
            "blocked" => Self::Blocked,
            "stopped" => Self::Stopped,
            _ => Self::Unknown,
        }
    }

    /// The legacy snapshot word this state serialises to.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Unknown => "unknown",
            Self::Starting => "starting",
            Self::Running => "running",
            Self::RecoveryRequired => "recovery-required",
            Self::Blocked => "blocked",
            Self::Stopped => "stopped",
        }
    }

    /// True only when the service is actively carrying traffic.
    pub fn is_active(self) -> bool {
        matches!(self, Self::Running)
    }

    /// True for a settled stopped state; the opposite of a transitional state.
    pub fn is_terminal(self) -> bool {
        matches!(self, Self::Stopped)
    }

    /// True for a state that exists only while startup or shutdown settles.
    pub fn is_transitional(self) -> bool {
        matches!(self, Self::Starting)
    }

    /// True when the state asks for a user or operator decision rather than an automatic retry.
    pub fn needs_intervention(self) -> bool {
        matches!(self, Self::RecoveryRequired | Self::Blocked)
    }
}

/// Upstream auto-follow state. Mirrors the legacy `followState` snapshot word.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FollowState {
    /// No follow attempt in flight (empty legacy word maps here).
    Idle,
    /// Migration to a new candidate is underway.
    Following,
    /// Migration settled on the candidate.
    Followed,
    /// Old and new endpoints both answered; hint only, no switch.
    Prompt,
    /// Last follow attempt failed.
    Failed,
}

impl FollowState {
    pub fn parse(raw: &str) -> Self {
        match raw.trim().to_ascii_lowercase().as_str() {
            "" | "idle" => Self::Idle,
            "following" => Self::Following,
            "followed" => Self::Followed,
            "prompt" => Self::Prompt,
            "follow-failed" | "failed" => Self::Failed,
            _ => Self::Idle,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Idle => "idle",
            Self::Following => "following",
            Self::Followed => "followed",
            Self::Prompt => "prompt",
            Self::Failed => "follow-failed",
        }
    }

    /// True while a migration is in flight and the snapshot still belongs to this attempt.
    pub fn in_flight(self) -> bool {
        matches!(self, Self::Following)
    }

    /// True for a settled outcome, success or failure alike.
    pub fn settled(self) -> bool {
        matches!(self, Self::Followed | Self::Failed)
    }
}

/// Ownership markers attached to a snapshot. A late or stale async result must not overwrite the
/// current UI state unless its generation, attempt token and target all match the snapshot's own.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct SnapshotProvenance {
    /// Snapshot generation: increments on config reload or service restart.
    pub generation: u64,
    /// Token identifying the current upstream switch / follow attempt.
    pub attempt_token: String,
    /// Identifier of the view, connection or rule this snapshot entry belongs to.
    pub target_id: String,
    /// Local timestamp the snapshot was produced at; free-form, matching the existing `time` field.
    pub produced_at: String,
}

impl SnapshotProvenance {
    /// True when this provenance carries no ownership markers: a legacy snapshot written before
    /// provenance existed. Legacy snapshots keep their tolerant behaviour — ownership checks do not
    /// block the UI.
    pub fn is_legacy(&self) -> bool {
        self.generation == 0 && self.attempt_token.is_empty() && self.target_id.is_empty()
    }

    /// True when an async result with these markers may update the snapshot. A legacy provenance
    /// (no markers) accepts the result; a populated provenance requires all three markers to match.
    pub fn owns_response(&self, generation: u64, attempt_token: &str, target_id: &str) -> bool {
        if self.is_legacy() {
            return true;
        }
        self.generation == generation
            && !self.attempt_token.is_empty()
            && self.attempt_token == attempt_token
            && self.target_id == target_id
    }
}

/// Command receipt lifecycle. The GUI submits intent; the service decides the state; the view only
/// renders the receipt word.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CommandReceipt {
    /// Request accepted by the channel, outcome not yet reported.
    Pending,
    /// Backend accepted the request; effect not yet verified by read-back.
    Accepted,
    /// Accepted plus read-back verification passed.
    Verified,
    /// Backend refused the request, with an error code.
    Rejected,
    /// Timeout or channel interruption; no conclusion obtained.
    Unconfirmed,
}

impl CommandReceipt {
    pub fn parse(raw: &str) -> Self {
        match raw.trim().to_ascii_lowercase().as_str() {
            "accepted" => Self::Accepted,
            "verified" => Self::Verified,
            "rejected" => Self::Rejected,
            "unconfirmed" => Self::Unconfirmed,
            _ => Self::Pending,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Pending => "pending",
            Self::Accepted => "accepted",
            Self::Verified => "verified",
            Self::Rejected => "rejected",
            Self::Unconfirmed => "unconfirmed",
        }
    }

    /// True once the request reached a settled conclusion (success, refusal or unknown).
    pub fn is_settled(self) -> bool {
        matches!(self, Self::Verified | Self::Rejected | Self::Unconfirmed)
    }
}

/// Error classification shared by diagnostics and the status line.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ErrorSeverity {
    /// Transient: network blip, controller briefly unreachable; automatic retry is appropriate.
    Retryable,
    /// Needs the user: config conflict, missing credential, invalid rule.
    Manual,
    /// Blocking: corrupted data, core cannot start.
    Fatal,
    /// Read-only diagnostic information; triggers no remediation action.
    Readonly,
}

impl ErrorSeverity {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Retryable => "retryable",
            Self::Manual => "manual",
            Self::Fatal => "fatal",
            Self::Readonly => "readonly",
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn service_state_parse_round_trip_and_classification() {
        for word in [
            "running",
            "starting",
            "recovery-required",
            "blocked",
            "stopped",
            "unknown",
        ] {
            let state = ServiceState::parse(word);
            assert_eq!(state.as_str(), word, "round trip {word}");
        }
        assert!(ServiceState::parse("running").is_active());
        assert!(!ServiceState::parse("starting").is_active());
        assert!(ServiceState::parse("stopped").is_terminal());
        assert!(ServiceState::parse("starting").is_transitional());
        assert!(ServiceState::parse("recovery-required").needs_intervention());
        assert!(ServiceState::parse("blocked").needs_intervention());
        assert!(!ServiceState::parse("running").needs_intervention());
        assert_eq!(ServiceState::parse("nonsense"), ServiceState::Unknown);
    }

    #[test]
    fn follow_state_parse_and_settlement() {
        assert_eq!(FollowState::parse(""), FollowState::Idle);
        assert_eq!(FollowState::parse("idle"), FollowState::Idle);
        assert!(FollowState::parse("following").in_flight());
        assert!(FollowState::parse("followed").settled());
        assert!(FollowState::parse("follow-failed").settled());
        assert_eq!(FollowState::parse("follow-failed").as_str(), "follow-failed");
    }

    #[test]
    fn legacy_provenance_accepts_results() {
        let legacy = SnapshotProvenance::default();
        assert!(legacy.is_legacy());
        assert!(legacy.owns_response(0, "", ""));
    }

    #[test]
    fn populated_provenance_must_match_all_markers() {
        let p = SnapshotProvenance {
            generation: 3,
            attempt_token: "attempt-7".into(),
            target_id: "upstream".into(),
            produced_at: "2026-12-27 05:00:00".into(),
        };
        assert!(p.owns_response(3, "attempt-7", "upstream"));
        // Wrong generation, token or target each reject the late result.
        assert!(!p.owns_response(4, "attempt-7", "upstream"));
        assert!(!p.owns_response(3, "attempt-8", "upstream"));
        assert!(!p.owns_response(3, "attempt-7", "rules"));
        // Empty token never counts as a match.
        assert!(!p.owns_response(3, "", "upstream"));
    }

    #[test]
    fn receipt_is_settled_only_for_concluded_outcomes() {
        assert!(CommandReceipt::Verified.is_settled());
        assert!(CommandReceipt::Rejected.is_settled());
        assert!(CommandReceipt::Unconfirmed.is_settled());
        assert!(!CommandReceipt::Pending.is_settled());
        assert!(!CommandReceipt::Accepted.is_settled());
        assert_eq!(CommandReceipt::parse("verified").as_str(), "verified");
    }

    #[test]
    fn provenance_serialises_with_camel_case_keys_and_defaults() {
        let p = SnapshotProvenance::default();
        let text = serde_json::to_string(&p).expect("serialize");
        let back: SnapshotProvenance = serde_json::from_str(&text).expect("deserialize");
        assert_eq!(p, back);
        assert!(text.contains("generation"));
        assert!(text.contains("attemptToken"));
        assert!(text.contains("targetId"));
    }

    #[test]
    fn severity_words_are_stable() {
        for sev in [
            ErrorSeverity::Retryable,
            ErrorSeverity::Manual,
            ErrorSeverity::Fatal,
            ErrorSeverity::Readonly,
        ] {
            assert!(!sev.as_str().is_empty());
        }
    }
}
