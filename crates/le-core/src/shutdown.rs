//! Graceful-exit marker: tell the next startup apart from a crash or kill.
//!
//! The marker lives at `data\shutdown.flag` (see [`AppPaths::shutdown_flag_file`]). The protocol the
//! supervisor follows is deliberate:
//!
//! * **Graceful exit:** write the flag before releasing the lease, then **leave it on disk**. Deleting it
//!   at the end would make the very next startup look like a crash.
//! * **Startup:** read the flag once. If it is present, the previous run stopped cleanly — consume it
//!   (delete) so the next cycle starts from a clean slate. If it is absent next to a state journal, the
//!   previous run crashed or was killed; if neither exists, this is the first install.

use crate::fsx::{atomic_write, local_stamp};
use crate::AppPaths;

/// How the previous run ended, as the startup can tell from the flag and the journal.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ExitKind {
    /// The clean-exit flag was present: the previous run shut down on purpose.
    Clean,
    /// No flag, but a state journal exists: the previous run crashed or was killed mid-flight.
    Crashed,
    /// Neither flag nor journal: a fresh install, there is nothing to clean up.
    FirstInstall,
}

impl ExitKind {
    /// Read the flag and the journal's presence. `state_exists` comes from `state.json`; callers decide
    /// how to surface the verdict.
    pub fn classify(paths: &AppPaths, state_exists: bool) -> Self {
        if paths.shutdown_flag_file().exists() {
            Self::Clean
        } else if state_exists {
            Self::Crashed
        } else {
            Self::FirstInstall
        }
    }
}

/// Write the clean-exit flag. Called on the graceful stop path, before the lease is released.
pub fn mark_clean(paths: &AppPaths) -> Result<(), String> {
    let body = format!("cleaned-at: {}\n", local_stamp());
    atomic_write(&paths.shutdown_flag_file(), body.as_bytes())
        .map_err(|err| format!("could not write shutdown flag: {err}"))
}

/// Remove the clean flag after a `Clean` startup has read it. Best-effort: a missing flag is fine.
pub fn consume_clean(paths: &AppPaths) {
    let _ = std::fs::remove_file(paths.shutdown_flag_file());
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lab(tag: &str) -> AppPaths {
        let dir = std::env::temp_dir().join(format!(
            "le-shutdown-{tag}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::SystemTime::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0)
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("data")).expect("data dir");
        AppPaths::from_root(dir)
    }

    #[test]
    fn clean_flag_present_means_graceful_then_consumed() {
        let paths = lab("clean");
        mark_clean(&paths).expect("write flag");
        assert!(paths.shutdown_flag_file().exists());
        assert_eq!(ExitKind::classify(&paths, true), ExitKind::Clean);
        consume_clean(&paths);
        assert!(!paths.shutdown_flag_file().exists());
        // After consume, a journal still present reads as crashed on the next boot — but the flag is gone
        // only because we just consumed it; the real crash path is covered below.
        assert_eq!(ExitKind::classify(&paths, true), ExitKind::Crashed);
    }

    #[test]
    fn no_flag_with_journal_is_a_crash() {
        let paths = lab("crash");
        std::fs::write(paths.state_file(), "{}").expect("journal");
        assert_eq!(ExitKind::classify(&paths, true), ExitKind::Crashed);
    }

    #[test]
    fn no_flag_and_no_journal_is_first_install() {
        let paths = lab("fresh");
        assert_eq!(ExitKind::classify(&paths, false), ExitKind::FirstInstall);
    }
}
