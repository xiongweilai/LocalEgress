//! K / M — the takeover state machine and the real-data projection contract.
//!
//! Pure types only: no I/O, no clock, no Windows calls. The service owns the transition, the timeout and
//! the controller sampling; `status.json` (`StatusSnapshot.takeover` / `.live`) is the single truth the
//! desktop window projects. Nothing here computes a verdict or invents a number.

use serde::{Deserialize, Serialize};

/// 30 s ceiling on `entering` and `releasing`: a takeover that cannot verify rolls back instead of
/// hanging in "接管中" forever (K2).
pub const TAKEOVER_TIMEOUT_MS: u64 = 30_000;
/// 60 real samples at one beat per second for the traffic curve (M4). Gaps stay gaps — never interpolated.
pub const MAX_LIVE_SAMPLES: usize = 60;
/// Recent active connections shown on the overview (U3 default 20; full list stays in diagnostics).
pub const MAX_LIVE_ROWS: usize = 20;
/// Bound on the step list shown while entering or releasing (K2 progress, one line per step).
pub const MAX_TAKEOVER_STEPS: usize = 16;

/// One user request in `data\takeover-request.json`, consumed once by the service.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct TakeoverIntent {
    /// `takeover` | `release` | `""`.
    pub intent: String,
    pub requested_at: String,
    pub requested_by: String,
}

impl TakeoverIntent {
    pub fn from_json(text: &str) -> Result<Self, serde_json::Error> {
        serde_json::from_str(text)
    }

    pub fn word(&self) -> &str {
        match self.intent.trim().to_ascii_lowercase().as_str() {
            "takeover" => "takeover",
            "release" => "release",
            _ => "",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TakeoverState {
    Standby,
    Entering,
    TakenOver,
    Releasing,
}

impl TakeoverState {
    pub fn as_str(&self) -> &'static str {
        match self {
            TakeoverState::Standby => "standby",
            TakeoverState::Entering => "entering",
            TakeoverState::TakenOver => "taken-over",
            TakeoverState::Releasing => "releasing",
        }
    }

    pub fn parse(text: &str) -> Option<Self> {
        match text.trim() {
            "standby" => Some(TakeoverState::Standby),
            "entering" => Some(TakeoverState::Entering),
            "taken-over" => Some(TakeoverState::TakenOver),
            "releasing" => Some(TakeoverState::Releasing),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TakeoverEvent {
    Enter,
    VerifyOk,
    Fail,
    Release,
    ReleaseDone,
    Timeout,
}

/// The only allowed edges: standby→entering→taken-over→releasing→standby, plus failure/timeout→standby.
/// Everything else returns `None`, so a stale request can never jump straight to "已接管".
pub fn transition(from: TakeoverState, event: TakeoverEvent) -> Option<TakeoverState> {
    use TakeoverEvent::*;
    use TakeoverState::*;
    match (from, event) {
        (Standby | TakenOver, Enter) => Some(Entering),
        (Entering, VerifyOk) => Some(TakenOver),
        (Entering, Fail | Timeout) => Some(Standby),
        (TakenOver, Release) => Some(Releasing),
        (Releasing, ReleaseDone | Fail | Timeout) => Some(Standby),
        _ => None,
    }
}

/// Published in `status.json` under `takeover`. The window never computes this itself.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct TakeoverStatus {
    /// `standby` | `entering` | `taken-over` | `releasing`.
    pub phase: String,
    /// Persisted intent: `takeover` | `release` | `""`.
    pub intent: String,
    pub since: String,
    /// Why a takeover was refused, rolled back, or why intent and reality differ. Empty when healthy.
    pub reason: String,
    /// One line per executed step, newest last.
    pub steps: Vec<String>,
    pub elapsed_ms: u64,
    /// Last verify verdict (`ok`, `verify-failed`, `heal-blocked`, `no-core`, `timeout-30s`, …).
    pub verify: String,
    pub verify_at: String,
    pub timeout_ms: u64,
    /// `gui` when the request came from the window; `boot` when restored after a service restart.
    pub requested_by: String,
    /// 6.1.0: what the temporary public-IPv6 block is doing right now — `blocked` while our firewall rule is
    /// in place, `off` when the tunnel carries IPv6 itself, `skipped:…` / `failed:…` when it could not be
    /// installed. Empty before the first takeover of this run.
    pub ipv6_guard: String,
    /// 6.1.4: what the temporary private/link-local DNS bypass block is doing right now — `blocked` while
    /// both protocol entries of our firewall rule are installed, `off` after every exit path cleared them,
    /// `failed:…` when the firewall refused. Empty before the first takeover of this run.
    pub dns_guard: String,
}

impl Default for TakeoverStatus {
    /// v5.1: the first beat of a fresh service is **standby**, spelled out.
    ///
    /// The derived default left `phase` empty, so the very first `status.json` a window reads carried
    /// `"phase": ""` — neither standby nor taken-over, and the stop path's "not standby → set standby" test
    /// read it as "already fine" and kept the empty string. Every consumer now has one word to trust.
    fn default() -> Self {
        Self {
            phase: TakeoverState::Standby.as_str().to_string(),
            intent: String::new(),
            since: String::new(),
            reason: String::new(),
            steps: Vec::new(),
            elapsed_ms: 0,
            verify: String::new(),
            verify_at: String::new(),
            timeout_ms: TAKEOVER_TIMEOUT_MS,
            requested_by: String::new(),
            ipv6_guard: String::new(),
            dns_guard: String::new(),
        }
    }
}

impl TakeoverStatus {
    pub fn state(&self) -> Option<TakeoverState> {        TakeoverState::parse(&self.phase)
    }

    pub fn taken_over(&self) -> bool {
        self.phase == TakeoverState::TakenOver.as_str()
    }

    pub fn in_flight(&self) -> bool {
        matches!(self.state(), Some(TakeoverState::Entering | TakeoverState::Releasing))
    }

    /// K5: intent says takeover while reality is standby — the window must say so verbatim with the reason.
    pub fn intent_mismatch(&self) -> bool {
        self.intent == "takeover" && self.phase == TakeoverState::Standby.as_str()
    }

    pub fn step(&mut self, text: impl Into<String>) {
        self.steps.push(text.into());
        if self.steps.len() > MAX_TAKEOVER_STEPS {
            self.steps.remove(0);
        }
    }

    pub fn set_state(&mut self, state: TakeoverState, stamp: &str) {
        self.phase = state.as_str().to_string();
        self.since = stamp.to_string();
        if self.timeout_ms == 0 {
            self.timeout_ms = TAKEOVER_TIMEOUT_MS;
        }
    }
}

/// One real 1 s sample, taken from the controller while in `taken-over`. `time` is the local stamp.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct LiveSample {
    pub time: String,
    pub up: u64,
    pub down: u64,
}

/// One active connection row (bounded to 20 on the overview; diagnostics keeps its own full table).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct LiveConnection {
    pub process: String,
    pub destination: String,
    pub rule: String,
    pub outbound: String,
}

/// M — real controller data only. `None` means "no reading", never zero and never an estimate.
/// Cleared to `Default` whenever the machine is not in `taken-over`, so old numbers cannot masquerade.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct LiveData {
    /// `controller` on a real sample, empty when standby.
    pub source: String,
    /// Local stamp of the last successful controller read (`HH:MM:SS`).
    pub updated_at: String,
    /// True only when the last sample succeeded.
    pub ok: bool,
    /// Why the last sample failed; empty when ok.
    pub error: String,
    pub up_bps: Option<u64>,
    pub down_bps: Option<u64>,
    pub active: Option<usize>,
    pub rows: Vec<LiveConnection>,
    pub exit_ip: String,
    pub exit_country: String,
    /// Up to 60 real 1 s samples. Missing beats are omitted, never filled in.
    pub samples: Vec<LiveSample>,
    /// M3 evidence chain: adapter name + ifIndex, default-route owner, last verify verdict and stamp.
    pub adapter_name: String,
    pub adapter_if_index: u32,
    pub default_route_owner: String,
    pub verify_result: String,
    pub verify_at: String,
}

impl LiveData {
    /// Called on every non-taken-over beat: no stale number may survive on screen (M1/M2).
    pub fn clear_for_standby(&mut self) {
        *self = Self::default();
    }

    pub fn push_sample(&mut self, sample: LiveSample) {
        self.samples.push(sample);
        if self.samples.len() > MAX_LIVE_SAMPLES {
            self.samples.remove(0);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_state_machine_has_exactly_one_happy_path_and_no_shortcuts() {
        assert_eq!(transition(TakeoverState::Standby, TakeoverEvent::Enter), Some(TakeoverState::Entering));
        assert_eq!(transition(TakeoverState::Entering, TakeoverEvent::VerifyOk), Some(TakeoverState::TakenOver));
        assert_eq!(transition(TakeoverState::TakenOver, TakeoverEvent::Release), Some(TakeoverState::Releasing));
        assert_eq!(transition(TakeoverState::Releasing, TakeoverEvent::ReleaseDone), Some(TakeoverState::Standby));
        assert_eq!(transition(TakeoverState::Entering, TakeoverEvent::Fail), Some(TakeoverState::Standby));
        assert_eq!(transition(TakeoverState::Entering, TakeoverEvent::Timeout), Some(TakeoverState::Standby));
        assert_eq!(transition(TakeoverState::Standby, TakeoverEvent::VerifyOk), None);
        assert_eq!(transition(TakeoverState::Standby, TakeoverEvent::ReleaseDone), None);
        assert_eq!(transition(TakeoverState::TakenOver, TakeoverEvent::Enter), Some(TakeoverState::Entering));
    }

    #[test]
    fn intent_words_round_trip_and_only_known_words_count() {
        let intent = TakeoverIntent::from_json(r#"{"intent":"takeover","requestedBy":"gui"}"#).unwrap();
        assert_eq!(intent.word(), "takeover");
        assert_eq!(TakeoverIntent::from_json(r#"{"intent":"RELEASE"}"#).unwrap().word(), "release");
        assert_eq!(TakeoverIntent::from_json(r#"{"intent":"force"}"#).unwrap().word(), "");
        assert_eq!(TakeoverIntent::default().word(), "");
    }

    #[test]
    fn intent_reality_mismatch_is_visible_and_carries_a_reason() {
        let mut status = TakeoverStatus::default();
        status.set_state(TakeoverState::Standby, "20:00:00");
        assert!(!status.intent_mismatch());
        status.intent = "takeover".to_string();
        status.reason = "strong-kill consent required".to_string();
        assert!(status.intent_mismatch());
        status.set_state(TakeoverState::TakenOver, "20:00:04");
        assert!(!status.intent_mismatch());
        assert!(status.taken_over());
        assert_eq!(status.timeout_ms, TAKEOVER_TIMEOUT_MS);
    }

    #[test]
    fn live_samples_are_bounded_and_standby_clears_every_number() {
        let mut live = LiveData::default();
        live.ok = true;
        live.up_bps = Some(1234);
        live.down_bps = Some(5678);
        for i in 0..75 {
            live.push_sample(LiveSample { time: format!("20:00:{i:02}"), up: i, down: i * 2 });
        }
        assert_eq!(live.samples.len(), MAX_LIVE_SAMPLES);
        assert_eq!(live.samples[0].time, "20:00:15");
        live.clear_for_standby();
        assert_eq!(live, LiveData::default());
        assert_eq!(live.up_bps, None, "no old speed may survive standby");
    }

    #[test]
    fn status_json_defaults_when_a_takeover_block_is_absent() {
        let s = le_core_status_without_takeover();
        assert_eq!(s.takeover, TakeoverStatus::default());
        assert_eq!(s.live, LiveData::default());
        // v5.1: the first beat is standby in words, not an empty string the window has to interpret.
        assert_eq!(s.takeover.phase, "standby");
        assert_eq!(s.takeover.state(), Some(TakeoverState::Standby));
        assert_eq!(s.takeover.timeout_ms, TAKEOVER_TIMEOUT_MS, "the 30 s window is stated from the first beat");
        assert!(!s.takeover.taken_over());
        assert!(!s.takeover.intent_mismatch());
    }

    fn le_core_status_without_takeover() -> crate::status::StatusSnapshot {
        crate::status::StatusSnapshot::from_json(r#"{"service":"running","health":true}"#).unwrap()
    }
}
