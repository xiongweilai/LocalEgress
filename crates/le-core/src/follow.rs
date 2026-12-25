//! Upstream auto-follow: the pure decision behind migrating the local proxy endpoint when it moves.
//!
//! The rule is a strict AND, by design: a port that answers on its own is just as likely to be another
//! application's proxy as it is to be the VPN the user switched to, so a new port alone is never enough.
//!
//! * **Old dead + new alive** → the old port stopped answering a real handshake and a new one answers one:
//!   follow, after the debounce.
//! * **Old alive + new alive** → prompt only; do not switch.
//! * **Old dead + no new** → hold, leave the existing upstream-down protection to the supervisor.
//!
//! This module owns no controller call, no process and no file: it turns two observations into a decision
//! so the service side can run the same verified hot-reload pipeline it already uses for a manual switch.

use std::time::{Duration, Instant};

use crate::config::UpstreamKind;

/// Debounce window: a candidate that changed within the last ten seconds is kept as the latest only;
/// rapid port churn does not start a migration on every beat.
pub const FOLLOW_WINDOW: Duration = Duration::from_secs(10);
/// Consecutive stable observations that must agree before a migration is ready.
pub const STABLE_HITS: u32 = 2;

/// A local proxy that answered a real handshake.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FollowCandidate {
    pub kind: UpstreamKind,
    pub host: String,
    pub port: u16,
    pub millis: u64,
}

impl FollowCandidate {
    /// `http 127.0.0.1:7897`, the shape status.json and the history both use.
    pub fn label(&self) -> String {
        format!("{} {}:{}", self.kind.as_str(), self.host, self.port)
    }

    fn identity(&self) -> (String, String, u16) {
        (self.kind.as_str().to_string(), self.host.to_ascii_lowercase(), self.port)
    }
}

/// What the decision asks the supervisor to do this beat.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FollowDecision {
    /// Nothing to do: old dead with no candidate, or conditions not yet met.
    Hold,
    /// Old and new are both alive: show the other port as a hint, do not switch.
    PromptOnly,
    /// The AND condition holds and the debounce has settled: migrate to this candidate.
    Ready(FollowCandidate),
}

/// Debounce state carried between beats. Cheap: no timers, no threads.
#[derive(Debug, Clone)]
pub struct FollowGuard {
    pending: Option<FollowCandidate>,
    stable_hits: u32,
    first_seen: Option<Instant>,
    /// A migration is in flight; new observations are ignored until it settles.
    in_flight: bool,
}

impl Default for FollowGuard {
    fn default() -> Self {
        Self::new()
    }
}

impl FollowGuard {
    pub fn new() -> Self {
        Self { pending: None, stable_hits: 0, first_seen: None, in_flight: false }
    }

    /// Mark a migration as underway. While set, [`observe`] answers [`FollowDecision::Hold`] so a second
    /// observation cannot start a parallel switch.
    pub fn set_in_flight(&mut self, value: bool) {
        self.in_flight = value;
        if !value {
            self.reset();
        }
    }

    /// Whether a migration is currently underway.
    pub fn is_in_flight(&self) -> bool {
        self.in_flight
    }

    /// Clear the pending candidate and stable counters after a migration finished or was abandoned.
    pub fn reset(&mut self) {
        self.pending = None;
        self.stable_hits = 0;
        self.first_seen = None;
    }

    /// Decide this beat.
    ///
    /// `old_alive` is the real-handshake result against the currently configured upstream. `candidates` are
    /// the local listeners that answered a handshake, already excluding the current endpoint and the
    /// pinned controller/hotspot ports.
    pub fn observe(&mut self, now: Instant, old_alive: bool, candidates: &[FollowCandidate]) -> FollowDecision {
        if self.in_flight {
            return FollowDecision::Hold;
        }

        let best = candidates.first().cloned();

        match (old_alive, best.clone()) {
            // Old still up, something else answers: hint only, never switch.
            (true, Some(_)) => FollowDecision::PromptOnly,
            // Old up, nothing else: hold.
            (true, None) => FollowDecision::Hold,
            // Old down, nothing answering: hold, upstream-down protection owns this.
            (false, None) => {
                self.reset();
                FollowDecision::Hold
            }
            // Old down, new alive: follow after the debounce.
            (false, Some(candidate)) => self.follow_ready(now, candidate),
        }
    }

    fn follow_ready(&mut self, now: Instant, candidate: FollowCandidate) -> FollowDecision {
        let same = self.pending.as_ref().map(|p| p.identity()) == Some(candidate.identity());
        if same {
            self.stable_hits = self.stable_hits.saturating_add(1);
        } else {
            // A different port replaced the candidate: the window keeps only the latest one.
            self.pending = Some(candidate.clone());
            self.stable_hits = 1;
            self.first_seen = Some(now);
        }

        // The candidate went stale: it was seen earlier but is gone from this sweep.
        if let Some(first) = self.first_seen {
            if now.duration_since(first) > FOLLOW_WINDOW && self.stable_hits < STABLE_HITS {
                self.reset();
                return FollowDecision::Hold;
            }
        }

        if self.stable_hits >= STABLE_HITS {
            FollowDecision::Ready(candidate)
        } else {
            FollowDecision::Hold
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cand(port: u16) -> FollowCandidate {
        FollowCandidate {
            kind: UpstreamKind::Socks5,
            host: "127.0.0.1".into(),
            port,
            millis: 3,
        }
    }

    #[test]
    fn old_alive_new_alive_is_prompt_only() {
        let mut guard = FollowGuard::new();
        let now = Instant::now();
        assert_eq!(guard.observe(now, true, &[cand(7897)]), FollowDecision::PromptOnly);
        // Hinting must not accumulate stable hits: the old port dying later still needs its own debounce.
        assert_eq!(guard.stable_hits, 0);
    }

    #[test]
    fn old_dead_no_candidate_holds() {
        let mut guard = FollowGuard::new();
        let now = Instant::now();
        assert_eq!(guard.observe(now, false, &[]), FollowDecision::Hold);
    }

    #[test]
    fn needs_two_stable_beats_before_ready() {
        let mut guard = FollowGuard::new();
        let now = Instant::now();
        assert_eq!(guard.observe(now, false, &[cand(7897)]), FollowDecision::Hold);
        // Second beat, same candidate.
        assert_eq!(guard.observe(now, false, &[cand(7897)]), FollowDecision::Ready(cand(7897)));
    }

    #[test]
    fn a_changing_port_resets_the_counter() {
        let mut guard = FollowGuard::new();
        let now = Instant::now();
        let _ = guard.observe(now, false, &[cand(7897)]);
        // A different port appears before the second stable beat.
        assert_eq!(guard.observe(now, false, &[cand(7890)]), FollowDecision::Hold);
        assert_eq!(guard.stable_hits, 1);
    }

    #[test]
    fn in_flight_holds_everything() {
        let mut guard = FollowGuard::new();
        guard.set_in_flight(true);
        let now = Instant::now();
        assert_eq!(guard.observe(now, false, &[cand(7897)]), FollowDecision::Hold);
        guard.set_in_flight(false);
        assert!(guard.pending.is_none(), "finishing clears the pending candidate");
    }
}
