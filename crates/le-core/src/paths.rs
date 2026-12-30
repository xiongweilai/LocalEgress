//! Layout resolution — `docs\contract-spec.md` §1.
//!
//! `<root>` comes from `LOCALEGRESS_ROOT` when set, otherwise from two levels above the running
//! executable (`bin\app\x.exe` → `<root>`). The production root is the machine-wide install directory.

use std::path::{Path, PathBuf};

#[derive(Clone)]
pub struct AppPaths {
    root: PathBuf,
}

impl AppPaths {
    pub const ROOT_ENV: &str = "LOCALEGRESS_ROOT";

    /// Resolve the root the way every shipped component does.
    pub fn discover() -> Self {
        if let Some(root) = std::env::var_os(Self::ROOT_ENV) {
            let root = PathBuf::from(root);
            if !root.as_os_str().is_empty() {
                return Self { root };
            }
        }
        let exe = std::env::current_exe().unwrap_or_else(|_| PathBuf::from("."));
        let root = exe
            .parent() // bin\app
            .and_then(Path::parent) // bin
            .and_then(Path::parent) // <root>
            .map(Path::to_path_buf)
            .unwrap_or_else(|| PathBuf::from("."));
        Self { root }
    }

    pub fn from_root(root: impl Into<PathBuf>) -> Self {
        Self { root: root.into() }
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    pub fn version_file(&self) -> PathBuf {
        self.root.join("VERSION")
    }

    pub fn config_file(&self) -> PathBuf {
        self.root.join("config").join("localegress.json")
    }

    pub fn data_dir(&self) -> PathBuf {
        self.root.join("data")
    }

    pub fn logs_dir(&self) -> PathBuf {
        self.data_dir().join("logs")
    }

    pub fn status_file(&self) -> PathBuf {
        self.data_dir().join("status.json")
    }

    pub fn state_file(&self) -> PathBuf {
        self.data_dir().join("state.json")
    }

    pub fn state_last_file(&self) -> PathBuf {
        self.data_dir().join("state.last.json")
    }

    pub fn recovery_request_file(&self) -> PathBuf {
        self.data_dir().join("recovery-request.json")
    }

    /// The window's "check now" request (spec M4). Consumed exactly once by the service.
    pub fn audit_request_file(&self) -> PathBuf {
        self.data_dir().join("audit-request.json")
    }

    /// A user-consented patch request (`j4.1` … `j4.4`). Consumed exactly once by the service.
    pub fn patch_request_file(&self) -> PathBuf {
        self.data_dir().join("patch-request.json")
    }

    /// T3.2: the leaks already seen, with the stamp of their first sighting. Written by the service after every
    /// report that carries a leak, read back at startup so "known since" is not reset by a restart.
    pub fn known_leaks_file(&self) -> PathBuf {
        self.data_dir().join("known-leaks.json")
    }

    /// j4.8: the window's answer to a strong-kill offer (`approved` | `rejected` | `restore` | `reoffer`).
    /// Consumed once.
    pub fn kill_request_file(&self) -> PathBuf {
        self.data_dir().join("kill-request.json")
    }

    /// j4.8: the executed kills, kept for K6's per-device hourly cap and the post-execution cooldown.
    /// K: one-shot takeover/release request written by the GUI (`data/takeover-request.json`).
    pub fn takeover_request_file(&self) -> PathBuf {
        self.data_dir().join("takeover-request.json")
    }

    /// K5: persisted takeover intent, restored on service restart (`data/takeover-intent.json`).
    pub fn takeover_intent_file(&self) -> PathBuf {
        self.data_dir().join("takeover-intent.json")
    }

    pub fn kill_state_file(&self) -> PathBuf {
        self.data_dir().join("kill-state.json")
    }

    pub fn proxy_backup_file(&self) -> PathBuf {
        self.data_dir().join("proxy-backup.json")
    }

    /// v5.1: the prior state of `DisableSmartNameResolution`, written before a takeover suppresses SMHNR and
    /// consumed by the symmetric restore on release / stop.
    pub fn smhnr_backup_file(&self) -> PathBuf {
        self.data_dir().join("smhnr-backup.json")
    }

    pub fn controller_file(&self) -> PathBuf {
        self.data_dir().join("controller.json")
    }

    /// Presence of this flag marks a graceful exit. It is written before the lease is released and
    /// deliberately **kept on disk**: the next startup reads it, then removes it. A missing flag next to
    /// a state journal means the previous run crashed or was killed.
    pub fn shutdown_flag_file(&self) -> PathBuf {
        self.data_dir().join("shutdown.flag")
    }

    pub fn generated_config(&self) -> PathBuf {
        self.root.join("bin").join("mihomo").join("config.generated.yaml")
    }

    /// The core-switch request written by the GUI (or by hand for the verification package).
    /// Consumed exactly once by the service, which owns stop/heal/start/verify/rollback.
    pub fn core_switch_request_file(&self) -> PathBuf {
        self.data_dir().join("core-switch-request.json")
    }

    pub fn core_dir(&self, kind: crate::config::CoreKind) -> PathBuf {
        match kind {
            crate::config::CoreKind::Mihomo => self.root.join("bin").join("mihomo"),
            crate::config::CoreKind::ClashRs => self.root.join("bin").join("clash-rs"),
        }
    }

    /// The config file a given core actually starts with.
    pub fn generated_config_for(&self, kind: crate::config::CoreKind) -> PathBuf {
        self.core_dir(kind).join("config.generated.yaml")
    }

    pub fn bin_app_dir(&self) -> PathBuf {
        self.root.join("bin").join("app")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fixed_paths_hang_off_the_root() {
        let p = AppPaths::from_root(r"C:\ProgramData\LocalEgress");
        assert_eq!(p.version_file(), PathBuf::from(r"C:\ProgramData\LocalEgress\VERSION"));
        assert_eq!(
            p.config_file(),
            PathBuf::from(r"C:\ProgramData\LocalEgress\config\localegress.json")
        );
        assert_eq!(p.status_file(), PathBuf::from(r"C:\ProgramData\LocalEgress\data\status.json"));
        assert_eq!(
            p.generated_config(),
            PathBuf::from(r"C:\ProgramData\LocalEgress\bin\mihomo\config.generated.yaml")
        );
        assert_eq!(p.logs_dir(), PathBuf::from(r"C:\ProgramData\LocalEgress\data\logs"));
    }

    #[test]
    fn env_var_wins_and_empty_env_is_ignored() {
        // Serialised inside one test so the process-wide variable cannot race another test.
        let previous = std::env::var_os(AppPaths::ROOT_ENV);

        std::env::set_var(AppPaths::ROOT_ENV, r"D:\lab-root");
        assert_eq!(AppPaths::discover().root(), Path::new(r"D:\lab-root"));

        std::env::set_var(AppPaths::ROOT_ENV, "");
        assert_ne!(AppPaths::discover().root(), Path::new(r"D:\lab-root"));

        match previous {
            Some(v) => std::env::set_var(AppPaths::ROOT_ENV, v),
            None => std::env::remove_var(AppPaths::ROOT_ENV),
        }
    }
}
