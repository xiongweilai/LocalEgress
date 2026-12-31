//! LocalEgress core — the data contract of the shipped C# build, in Rust.
//!
//! The single source of truth is `docs\contract-spec.md` in the C# reference tree. This crate implements the parts
//! that are pure data plus the rules that can be tested without a machine: the config schema with its
//! defaults, the status snapshot, the takeover journal, the controller record (with a secret-safe `Debug`),
//! the layout resolution, and the diagnostic masking pass.
//!
//! Nothing here launches a process. The native Windows layer (`win`) and the lease (`lease`) reached the
//! machine through Win32 syscalls directly in R2 — no shell, no child process, no text scraping.
//!
//! ```no_run
//! use le_core::{LocalEgressConfig, StatusSnapshot};
//!
//! let cfg = LocalEgressConfig::from_json(r#"{"version":1}"#).unwrap();
//! assert!(cfg.hotspot_compat_enabled());
//! let status = StatusSnapshot::from_json("{}").unwrap();
//! assert!(!status.recovery_is_blocked());
//! ```

/// Fork core image name (F3): LocalEgress-owned process identity, no
/// `clash`/`mihomo`/`Meta` brand string. Lives in `bin\clash-rs\`.
pub const FORK_CORE_EXE: &str = "LocalEgress-Engine.exe";

pub mod audit;
pub mod clashrs;
pub mod config;
pub mod connections;
pub mod controller;
pub mod diag;
pub mod follow;
pub mod fsx;
pub mod history;
pub mod journal;
pub mod lease;
pub mod metrics;
pub mod paths;
pub mod probe;
pub mod render;
pub mod rendered;
pub mod rules;
pub mod shutdown;
pub mod status;
pub mod takeover;
pub mod version;
pub mod win;

pub use audit::{
    transition, AuditEvent, AuditReport, AuditState, AuditStatus, AuditTier, ExitSource, ProbeId,
    ProbeResult, Verdict, PROBE_COUNT,
};
pub use config::{
    AuditConfig, ConfigError, ControllerSection, CoreKind, DnsConfig, DnsMode, GeoConfig,
    GovernorConfig, IpConfig, LocalEgressConfig, PathsConfig, ProxyAction, ProxyPolicyConfig,
    ProxyPolicyMode, RulesConfig, RulesPreset, SupervisorConfig, TunConfig, TunStack,
    UpstreamConfig, UpstreamKind, CONFIG_VERSION,
};
pub use config::tun_device_name;
pub use connections::{summarize as summarize_connections, ConnectionsSummary};
pub use controller::{ControllerClient, ControllerConfig, ControllerError, Expectation};
pub use diag::{classify_ipv4, redact, Ipv4Class, Redaction};
pub use follow::{FollowCandidate, FollowDecision, FollowGuard, FOLLOW_WINDOW, STABLE_HITS};
pub use fsx::{atomic_write, format_local, local_stamp, read_text, utc_compact, RotatingLogger};
pub use history::{
    push_history, read_upstream_history, record_upstream_history, remove_upstream_history,
    HISTORY_MAX, UpstreamHistoryDto, UpstreamHistoryEntry,
};
pub use journal::{ProcessIdentity, RecoveryRequest, StateJournal};
pub use lease::{
    Lease, LeaseError, LeaseOptions, LeasePhase, Takeover, LEASE_OWNER, PHASE_ACQUIRING,
    PHASE_ACTIVE, PHASE_RELEASING,
};
pub use paths::AppPaths;
pub use probe::{handshake_kind, http_connect_greeting, probe_kind, HandshakeAnswer};
pub use render::{
    check as check_rendered, render as render_config, render_checked, write as write_rendered,
    ControllerBinding, RenderError, RenderInput, Rendered,
};
pub use rules::{render_preview as render_rules_preview, CustomRule};
pub use shutdown::{consume_clean, mark_clean, ExitKind};
pub use status::StatusSnapshot;
