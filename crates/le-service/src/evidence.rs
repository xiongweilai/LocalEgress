//! The evidence layer (review R2, L1–L7): what this service decided about the machine, one line per fact.
//!
//! Same file and shape as the audit lines — `时间戳 事件名 key=value` — and every value is one token, so a line
//! can be grepped and cut without quoting rules. Nothing here changes a decision: these lines describe a
//! decision that was already taken elsewhere, which is why a failed write may be ignored (L11).

use le_core::fsx::RotatingLogger;
use std::time::Instant;

/// The tunnel's internal five states (L1). They never reach `status.json`; the snapshot carries the audit's
/// words and the core facts.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TunPhase {
    NotStarted,
    Starting,
    Healthy,
    NotServing,
    StartRefused,
}

impl TunPhase {
    pub fn as_str(&self) -> &'static str {
        match self {
            TunPhase::NotStarted => "not-started",
            TunPhase::Starting => "starting",
            TunPhase::Healthy => "tun-healthy",
            TunPhase::NotServing => "tun-not-serving",
            TunPhase::StartRefused => "start-refused",
        }
    }
}

/// One token from arbitrary text: whitespace and `=` would split the line, so they become `_` and `-`.
pub fn value(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    for ch in raw.chars() {
        match ch {
            ' ' | '\t' | '\n' | '\r' => out.push('_'),
            '=' => out.push('-'),
            _ => out.push(ch),
        }
    }
    let trimmed = out.trim_matches('_').to_string();
    if trimmed.is_empty() {
        "none".to_string()
    } else {
        trimmed
    }
}

/// `event k=v k=v`, with every value passed through [`value`].
pub fn line(event: &str, pairs: &[(&str, &str)]) -> String {
    let mut out = String::from(event);
    for (key, raw) in pairs {
        out.push(' ');
        out.push_str(key);
        out.push('=');
        out.push_str(&value(raw));
    }
    out
}

/// The identity this service runs as, for lines that need it (R2.3: a failed `pnputil` names its account).
///
/// Read from the process environment only — the service runs as `LocalSystem` on almost every install, and a
/// token lookup would be a machine query inside a log path. `unknown` when the variables are absent.
pub fn service_account() -> String {
    let user = std::env::var("USERNAME").unwrap_or_default();
    let domain = std::env::var("USERDOMAIN").unwrap_or_default();
    match (domain.trim().is_empty(), user.trim().is_empty()) {
        (true, true) => "unknown".to_string(),
        (true, false) => user,
        (false, _) => format!(r"{domain}\{user}"),
    }
}

/// The run's own record: the tunnel's state, and how often a core was spawned (a restart storm is countable).
pub struct Ledger {
    phase: TunPhase,
    spawns: u32,
    last_spawn: Option<Instant>,
}

impl Default for Ledger {
    fn default() -> Self {
        Self::new()
    }
}

impl Ledger {
    pub fn new() -> Self {
        Self { phase: TunPhase::NotStarted, spawns: 0, last_spawn: None }
    }

    /// Move the tunnel state and write the `tun-state` line. A move to the state it is already in writes
    /// nothing: the point of the line is the transition.
    pub fn tun(&mut self, next: TunPhase, reason: &str, watcher: &RotatingLogger) {
        if self.phase == next {
            return;
        }
        let from = self.phase;
        self.phase = next;
        watcher
            .write_line(&line(
                "tun-state",
                &[("from", from.as_str()), ("to", next.as_str()), ("reason", reason)],
            ))
            .ok();
    }

    /// The version boundary (L1): a line per service start, so an overlay upgrade is visible in the log even
    /// when nothing else changed.
    pub fn boot(&mut self, version: &str, watcher: &RotatingLogger) {
        watcher
            .write_line(&line(
                "tun-state",
                &[("version", version), ("to", TunPhase::NotStarted.as_str()), ("reason", "service-start")],
            ))
            .ok();
    }

    /// Count a spawn and write the line; `gap` is the distance from the previous spawn, `first` on the first.
    pub fn spawned(&mut self, pid: u32, watcher: &RotatingLogger) {
        self.spawns += 1;
        let gap = self
            .last_spawn
            .map(|at| format!("{}ms", at.elapsed().as_millis()))
            .unwrap_or_else(|| "first".to_string());
        self.last_spawn = Some(Instant::now());
        watcher
            .write_line(&line(
                "core-spawn",
                &[("n", &self.spawns.to_string()), ("pid", &pid.to_string()), ("gap", &gap)],
            ))
            .ok();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_value_never_carries_a_space_or_an_equals_sign() {
        assert_eq!(value("a b\tc"), "a_b_c");
        assert_eq!(value("k=v"), "k-v");
        assert_eq!(value("  "), "none");
        assert_eq!(value(""), "none");
        // Chinese text is kept: the log is UTF-8 and the reader greps by key.
        assert_eq!(value("另一个程序 持有"), "另一个程序_持有");
    }

    #[test]
    fn the_line_is_the_event_then_its_pairs() {
        assert_eq!(
            line("tun-state", &[("from", "not-started"), ("to", "starting"), ("reason", "boot core spawn")]),
            "tun-state from=not-started to=starting reason=boot_core_spawn"
        );
        assert_eq!(line("heal", &[("verdict", "clean")]), "heal verdict=clean");
    }

    #[test]
    fn every_tun_phase_has_its_own_word() {        let words: Vec<&str> = [
            TunPhase::NotStarted,
            TunPhase::Starting,
            TunPhase::Healthy,
            TunPhase::NotServing,
            TunPhase::StartRefused,
        ]
        .iter()
        .map(TunPhase::as_str)
        .collect();
        assert_eq!(words, vec!["not-started", "starting", "tun-healthy", "tun-not-serving", "start-refused"]);
    }

    /// R2.3: the account is one token — the log format has no room for a domain with a space in it.
    #[test]
    fn the_service_account_is_one_token() {
        assert!(!service_account().is_empty());
        assert!(!service_account().contains(' '));
    }

    /// R2.8: one shape assertion per new line class. The pairs are the ones the supervisor passes; a rename
    /// on either side breaks this test instead of quietly changing the log's grammar.
    #[test]
    fn every_evidence_line_class_keeps_its_shape() {
        type Case = (&'static str, Vec<(&'static str, &'static str)>, &'static str);
        let cases: [Case; 8] = [
            (
                "tun-state",
                vec![("from", "not-started"), ("to", "starting"), ("reason", "boot-core-spawn")],
                "tun-state from=not-started to=starting reason=boot-core-spawn",
            ),
            ("core-spawn", vec![("n", "1"), ("pid", "4242"), ("gap", "first")], "core-spawn n=1 pid=4242 gap=first"),
            (
                "heal",
                vec![("phase", "exit"), ("trigger", "boot-start"), ("verdict", "clean"), ("basis", "adapter-none+pnp-none")],
                "heal phase=exit trigger=boot-start verdict=clean basis=adapter-none+pnp-none",
            ),
            (
                "pnputil",
                vec![("cmd", "pnputil-remove-device:LocalEgress"), ("exit", "0"), ("gone", "1"), ("waited", "512ms")],
                "pnputil cmd=pnputil-remove-device:LocalEgress exit=0 gone=1 waited=512ms",
            ),
            (
                "holder",
                vec![("pid", "7"), ("path", "D:\\Other\\mihomo.exe"), ("rule", "outside-root"), ("verdict", "foreign")],
                "holder pid=7 path=D:\\Other\\mihomo.exe rule=outside-root verdict=foreign",
            ),
            (
                "verify",
                vec![("result", "failed"), ("reason", "tun-enable-false")],
                "verify result=failed reason=tun-enable-false",
            ),
            (
                "recovery",
                vec![("phase", "cooldown-enter"), ("wait_ms", "9000")],
                "recovery phase=cooldown-enter wait_ms=9000",
            ),
            (
                "cutover",
                vec![("phase", "stop"), ("request", "scm"), ("core-exit", "job-object")],
                "cutover phase=stop request=scm core-exit=job-object",
            ),
        ];
        for (event, pairs, expected) in cases {
            assert_eq!(line(event, &pairs), expected);
        }
    }

    fn logger(tag: &str) -> (RotatingLogger, std::path::PathBuf) {
        let dir = std::env::temp_dir().join(format!(
            "le-evidence-{tag}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::SystemTime::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0)
        ));
        std::fs::create_dir_all(&dir).expect("dir");
        (RotatingLogger::new(dir.join("watcher.log"), 10, 5), dir)
    }

    #[test]
    fn a_state_change_is_written_once_and_a_repeat_is_not() {
        let (log, dir) = logger("tun");
        let mut ledger = Ledger::new();
        ledger.boot("2.3.0", &log);
        ledger.tun(TunPhase::Starting, "boot-core-spawn", &log);
        ledger.tun(TunPhase::Starting, "again", &log);
        ledger.tun(TunPhase::Healthy, "verify-ok", &log);
        let text = std::fs::read_to_string(log.path()).unwrap_or_default();
        assert!(text.contains("tun-state version=2.3.0 to=not-started reason=service-start"), "{text}");
        assert!(text.contains("tun-state from=not-started to=starting reason=boot-core-spawn"), "{text}");
        assert!(text.contains("tun-state from=starting to=tun-healthy reason=verify-ok"), "{text}");
        assert!(!text.contains("reason=again"), "a repeat is not a transition: {text}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn spawns_are_counted_with_their_gap() {
        let (log, dir) = logger("spawn");
        let mut ledger = Ledger::new();
        ledger.spawned(101, &log);
        ledger.spawned(102, &log);
        let text = std::fs::read_to_string(log.path()).unwrap_or_default();
        assert!(text.contains("core-spawn n=1 pid=101 gap=first"), "{text}");
        assert!(text.contains("core-spawn n=2 pid=102 gap="), "{text}");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
