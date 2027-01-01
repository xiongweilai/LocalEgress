//! The supervisor: lease → core → liveness → status tick → recovery → graceful stop.
//!
//! Contract §3 (status snapshot), §9 (recovery), §10 (the tick budget) and §11 (log ceilings). One tick is
//! 2 s and rewrites `status.json` atomically; the controller is probed at start and after a recovery, not on
//! every tick, because a probe carries an 8 s timeout and a hung controller must not stall the heartbeat.
//! The start-up budget is 15 s (a cold core has to load its geo databases before it binds), but a core that
//! exits is noticed on the first poll instead of being waited out.
//!
//! Stop order is fixed and matters: the core dies with its job object first, then the final snapshot says
//! `health: false` / `leasePhase: RELEASING`, then the lease is released. A reader (GUI, `verify.ps1`) never
//! sees "healthy" after the core is gone.

use std::fs;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use le_core::clashrs;
use le_core::config::CoreKind;
use le_core::controller::{ControllerClient, Expectation};
use le_core::follow::{FollowCandidate, FollowDecision, FollowGuard};
use le_core::fsx::{atomic_write, read_text, local_stamp, RotatingLogger};
use le_core::history::record_upstream_history;
use le_core::journal::{KillRequest, RecoveryRequest, StateJournal};
use le_core::lease::{Lease, LeaseError, LeaseOptions, LeasePhase, DEFAULT_STALE_AFTER, LEASE_OWNER};
use le_core::probe::{handshake_kind, probe_kind};
use le_core::render;
use le_core::shutdown::{consume_clean, mark_clean, ExitKind};
use le_core::status::StatusSnapshot;
use le_core::takeover::{TakeoverEvent, TakeoverIntent, TakeoverState, TAKEOVER_TIMEOUT_MS};
use le_core::win::adapter;
use le_core::win::listeners::{list_tcp_listeners, TcpListenerInfo};
use le_core::win::pregate;
use le_core::win::process::{path_of, pids_under, start_ticks};
use le_core::win::route;
use le_core::{AppPaths, LocalEgressConfig};

use crate::audit_runner::{self, AuditRuntime, Startup};
use crate::evidence::{self, Ledger, TunPhase};

/// Bound on the upstream socket check. A listening socket answers in microseconds; anything slower is a
/// fact worth reporting as "not reachable" rather than blocking the heartbeat.
const UPSTREAM_PROBE_TIMEOUT: Duration = Duration::from_millis(300);

/// What mihomo writes when it cannot create its tunnel. Any of these in the lines this start appended
/// means the core is alive and answering on 9090 with no TUN — the exact state that used to be reported
/// as "recovery finished: controller answered" while `/connections` stayed at zero forever.
const TUN_START_ERROR_MARKERS: [&str; 3] = [
    "Start TUN listening error",
    "Cannot create a file when that file already exists",
    "configure tun interface",
];

/// The state word written when the controller answers but the tunnel never came up. Distinct from the
/// generic `recovery-required` so a view can say "TUN did not take over" instead of "something failed".
const TUN_START_FAILED: &str = "tun-start-failed";

/// How long the verifier waits before it is willing to call a start healthy.
///
/// The core writes its TUN complaint to stderr, which is appended to `mihomo.log` by the parent's handle;
/// the line can land slightly *after* the controller answers. 2.2.13 read the log once, accepted a
/// pre-existing adapter as proof, and returned before the complaint was on disk. Nothing is accepted as
/// healthy until this window has passed, so the log always gets a fair look.
const TUN_LOG_SETTLE: Duration = Duration::from_millis(1500);

/// Total budget for the tunnel to appear after the controller answers. Generous on purpose: a healthy
/// start must never be misread as a failure, while a stale adapter is caught by the index test, not time.
const TUN_SETTLE: Duration = Duration::from_secs(8);

/// Minimum gap between a failed TUN start and the next attempt a recovery request may trigger.
///
/// The field run of 2.2.15 answered five recovery requests in three minutes, each spawn dying on the same
/// name collision within half a second; the device that blocked it needed only a few seconds more to unload.
const RECOVERY_COOLDOWN: Duration = Duration::from_secs(5);

use crate::core_proc::{self, CoreProcess, CoreSpec};
use crate::hotspot::{self, Action as HotspotAction, Binding, Machine as HotspotMachine, Phase};
use crate::kill_foreign::{self, KillBook};
use crate::live::{self, LiveSampler};
use crate::takeover as takeover_io;
use crate::tun_heal;

/// Lab override for the core command line; unset in production.
pub const CORE_CMD_ENV: &str = "LOCALEGRESS_CORE_CMD";

/// How the supervisor behaves. Defaults are the contract values; the lab overrides the core command.
#[derive(Debug, Clone)]
pub struct SupervisorConfig {
    pub root: PathBuf,
    /// `status.json` rewrite period (contract §3: about one second; the shipped build uses 2 s).
    pub tick: Duration,
    /// Budget for the core to answer on the controller port.
    pub liveness_timeout: Duration,
    /// How often to look at the stop flag while waiting.
    pub poll: Duration,
    /// Age after which an `ACTIVE` journal is considered abandoned.
    pub stale_after: Duration,
    pub mutex_name: String,
    /// `Some` when `LOCALEGRESS_CORE_CMD` is set.
    pub core_command: Option<String>,
    /// A lab / test run. The adapter table on the machine belongs to the real service, so a hermetic run
    /// never removes an adapter and never treats one as proof: it is a stub core, not the shipped one.
    pub hermetic: bool,
    /// Who asked this process to stop: `scm`, `console` or `unspecified`. Recorded in the cutover line (R2.7)
    /// so an overlay upgrade's stop request is attributable.
    pub stop_source: &'static str,
    /// v6.1.1: readings fed to the network pre-gate instead of the live machine. Only a lab sets this (the
    /// stub-core tests must be able to exercise a refusal without depending on the host's tunnel table).
    pub pregate_readings: Option<PregateReadings>,
}

/// The three live facts the network pre-gate judges, gathered together so a test can hand in fixtures.
#[derive(Debug, Clone)]
pub struct PregateReadings {
    pub ours: String,
    pub default_route_device: String,
    pub foreign_tun_device: String,
    pub dns: Vec<(String, String)>,
}

impl SupervisorConfig {
    pub fn for_root(root: impl Into<PathBuf>) -> Self {
        let core_command = std::env::var(CORE_CMD_ENV).ok().filter(|value| !value.trim().is_empty());
        Self {
            root: root.into(),
            tick: Duration::from_secs(2),
            // A cold mihomo has to mmap a 60 MB binary, load three geo databases and create the TUN before
            // it binds the controller; 8 s was tight enough that a slow disk read as "controller dead".
            // 15 s still fails far earlier than a human would notice, and a core that exits is caught
            // immediately by the child-process check inside the wait loop.
            liveness_timeout: Duration::from_secs(15),
            poll: Duration::from_millis(100),
            stale_after: DEFAULT_STALE_AFTER,
            mutex_name: le_core::lease::DEFAULT_MUTEX_NAME.to_string(),
            core_command,
            hermetic: false,
            stop_source: "unspecified",
            pregate_readings: None,
        }
    }
}

/// Why `run` returned.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RunOutcome {
    /// Another instance holds the lease. Nothing was written.
    LeaseBusy(String),
    Stopped,
    Failed(String),
}

impl RunOutcome {
    pub fn exit_code(&self) -> u8 {
        match self {
            Self::Stopped => 0,
            Self::Failed(_) => 1,
            Self::LeaseBusy(_) => 4,
        }
    }
}

pub struct Supervisor {
    cfg: SupervisorConfig,
}

impl Supervisor {
    pub fn new(cfg: SupervisorConfig) -> Self {
        Self { cfg }
    }

    /// Run until `stop` is set. The caller owns the flag (console handler, SCM handler or a test).
    pub fn run(&self, stop: &AtomicBool) -> RunOutcome {
        let paths = AppPaths::from_root(self.cfg.root.clone());
        let loaded = read_settings_loaded(&paths);
        let settings = loaded.settings;
        let mut active_core = settings.core;
        let logs = Logs {
            guard: RotatingLogger::from_supervisor(paths.logs_dir().join("guard.log"), &settings.supervisor),
            watcher: RotatingLogger::from_supervisor(paths.logs_dir().join("watcher.log"), &settings.supervisor),
        };
        // H1/H4: every absent field migrated to the 3.0 default is written to the log, never applied in silence.
        for line in &loaded.migrations {
            logs.watcher.write_line(line).ok();
            logs.guard(line);
        }
        // The evidence layer's own memory of this run (R2/L1, L6): every tunnel transition and spawn is written
        // here as it happens, so a later reader can count restarts instead of inferring them from gaps.
        let mut ledger = Ledger::new();

        // Did the previous run stop on purpose, crash, or is this a fresh install? The shutdown flag is
        // the only signal that distinguishes a graceful exit from a kill/crash; the journal tells us whether
        // there was ever a run to clean up after.
        let state_exists = paths.state_file().exists();
        let exit_kind = ExitKind::classify(&paths, state_exists);
        match exit_kind {
            ExitKind::Clean => {}
            ExitKind::Crashed => self.reap_orphan_core(&paths, &logs),
            ExitKind::FirstInstall => {}
        }

        // The lease comes first: a second instance must not write a single byte of the root.
        let lease_options = LeaseOptions::new(paths.state_file())
            .with_mutex_name(self.cfg.mutex_name.clone())
            .with_stale_after(self.cfg.stale_after);
        let (mut lease, takeover) = match Lease::acquire(&lease_options) {
            Ok(pair) => pair,
            Err(LeaseError::Busy { .. } | LeaseError::Mutex(_)) => {
                return RunOutcome::LeaseBusy(format!(
                    "another LocalEgress instance holds {}",
                    self.cfg.mutex_name
                ))
            }
            Err(other) => return RunOutcome::Failed(format!("lease: {other}")),
        };

        logs.guard(&format!(
            "supervisor start: root {} version {}",
            paths.root().display(),
            le_core::version::read(paths.root()).unwrap_or_else(|| "unknown".to_string())
        ));
        if let Some(takeover) = takeover {
            logs.guard(&format!(
                "lease {} taken over: {} (previous {} {})",
                lease.lease_id(),
                takeover.reason,
                takeover.previous_phase,
                takeover.previous_lease_id
            ));
        }
        logs.guard(&format!("lease {} acquired, phase {}", lease.lease_id(), lease.phase()));
        // R2.7 / L1: one version boundary line per service start, so an overlay upgrade is visible in the log
        // even when nothing else changed. Written after the lease, because an instance that lost the race must
        // not leave a trace in this root.
        ledger.boot(
            &le_core::version::read(paths.root()).unwrap_or_else(|| "unknown".to_string()),
            &logs.watcher,
        );
        // The clean flag has done its job now that this instance owns the lease; remove it so a later crash
        // is recognised as a crash rather than mistaken for another graceful exit.
        if exit_kind == ExitKind::Clean {
            consume_clean(&paths);
            logs.guard("previous run stopped on purpose; clean-exit flag consumed");
        }

        let mut status = StatusSnapshot {
            service: "starting".to_string(),
            lease_owner: LEASE_OWNER.to_string(),
            lease_id: lease.lease_id().to_string(),
            lease_phase: lease.phase().as_str().to_string(),
            // `hotspotCompat` in the snapshot means "the TUN is yielded right now", not "the feature is
            // configured". The config flag lives in the runtime below; the snapshot starts honest: false.
            hotspot_compat: false,
            core_kind: active_core.as_str().to_string(),
            ..Default::default()
        };
        // K5: the persisted takeover intent is read before the first publish, so a window opened right after
        // a restart already sees "意图接管·实际待机" instead of a silent standstill.
        let boot_intent = takeover_io::load_intent(&paths);
        if let Some(intent) = &boot_intent {
            status.takeover.intent = intent.intent.clone();
            status.takeover.requested_by = "boot".to_string();
            if intent.word() == "takeover" {
                status.takeover.reason = "服务重启后按接管意图恢复中".to_string();
            }
        }
        self.publish(&paths, &mut status, &logs);

        // v5.1: a crash or a kill during a takeover leaves the resolver policy in place with nobody left to
        // undo it. The backup file is the only proof we wrote it, so the first thing a new instance does is put
        // it back; a boot that then takes over seals it again on purpose.
        self.restore_parallel_dns(&paths, &logs);
        // 6.1.0: same reason, one layer down — a crash during a v4-only takeover leaves the public-IPv6 block
        // behind with nobody left to remove it. The rule is ours by name, so a new instance deletes it first.
        self.restore_public_ipv6(&mut status, &logs);
        // 6.1.4: same for the private/link-local DNS bypass block — a crash during takeover leaves the rule
        // behind with nobody left to remove it, so a new instance clears it by name first.
        self.restore_dns_bypass(&mut status, &logs);

        // The file the core is started with is rendered here, not shipped: a stale config from the previous
        // install would otherwise run with rules nobody asked for. A failed render is reported and does not
        // stop the service — the previous file stays, and `status.json` says what went wrong.
        self.render_configs(&paths, &settings, active_core, &mut status, &logs);

        let mut hotspot = HotspotRuntime::new(&paths, &settings, &logs);
        let mut live = LiveState::new(&settings);
        let mut follow = FollowGuard::new();
        live.observe(&paths, &settings, &mut status, active_core);
        self.publish(&paths, &mut status, &logs);

        // ---- the thunder check's gate (spec S1–S3) -------------------------
        //
        // A service that grabs the tunnel before it knows the upstream can carry a packet is the 2.2.x
        // behaviour this milestone replaces. The audit goes first; a core is only spawned when the user has
        // asked for a takeover (patch j4.1) or when the audit is switched off in the config.
        let mut audit = AuditRuntime::new();
        // G1: the audit's core label starts at the core this run will spawn, and is refreshed each tick
        // from status.core_kind so a live switch is seen at the next check.
        audit.set_core(active_core);
        // T3.2: the leak book is loaded before the first check, so a leak the machine has carried since the
        // previous boot still reads as "known since <that time>", not as a fresh finding.
        audit.load_known(paths.known_leaks_file());
        let startup = if settings.audit.is_enabled() {
            let base = status.clone();
            let publish_audit = |state: &le_core::audit::AuditStatus| {
                let mut snap = base.clone();
                snap.audit = state.clone();
                self.publish(&paths, &mut snap, &logs);
            };
            audit.wait_then_check(&settings, &logs.watcher, stop, &publish_audit)
        } else {
            Startup::Proceed
        };
        // ---- v6.1.1: the hard network pre-gate, on the boot path too --------------
        //
        // The service is `Automatic` and the persisted intent still says "takeover", so a reboot used to walk
        // straight into the deadlock: a rival TUN holding the fake-ip pool and the default route, our core
        // spawned anyway, every packet pushed at an address only the rival understands. The gate runs before
        // `heal_before_start` and before any spawn, so a hit cannot leave a half-started tunnel behind.
        let startup = match startup {
            Startup::Proceed => match self.net_pregate(active_core, &settings, &mut status, &logs, "boot-start") {
                Some(_) => {
                    status.takeover.verify.clear();
                    status.takeover.verify_at.clear();
                    self.publish(&paths, &mut status, &logs);
                    Startup::Standby
                }
                None => Startup::Proceed,
            },
            other => other,
        };
        if startup == Startup::Stop {
            logs.guard("stopped while waiting for the upstream; no TUN was created");
            return self.stop(paths, &settings, active_core, &mut lease, None, &mut status, &logs, &mut ledger);
        }
        audit.set_fingerprint(&audit_runner::fingerprint(&status));

        let mut core: Option<CoreProcess> = None;
        let mut tun_baseline: Option<TunnelId> = None;
        let mut tun_healed = false;
        if startup == Startup::Proceed {
            // Before a core can create its tunnel, the machine has to be free of the previous attempt: an
            // orphan core of ours still holding the adapter, and the adapter itself when a crash left it
            // behind.
            let heal = self.heal_before_start(&paths, &settings, &logs, "boot-start", active_core);
            tun_baseline = heal.baseline;
            tun_healed = heal.healed;
            // A leftover adapter that could not be removed is a hard stop: the core would bind 9090, fail to
            // create the TUN and carry nothing, which is exactly the false green this release is about.
            core = match heal.blocked {
                Some(reason) => {
                    ledger.tun(TunPhase::StartRefused, "heal-blocked", &logs.watcher);
                    self.record_tun_failure(&paths, &mut status, &logs, reason);
                    None
                }
                None => {
                    ledger.tun(TunPhase::Starting, "boot-core-spawn", &logs.watcher);
                    let spawned = self.start_core(&paths, &mut status, &logs, &mut ledger, active_core);
                    if spawned.is_none() {
                        ledger.tun(TunPhase::NotServing, "core-did-not-start", &logs.watcher);
                    }
                    spawned
                }
            };
            let core_log_mark = core_proc::log_size(paths.root());
            // A core that failed to start, or one that does not answer, must not be reported as running. Nor
            // may one that answers while its TUN create failed: that one is alive but carries nothing.
            let ready = core.is_some()
                && self.wait_for_controller(&paths, stop, &mut status, &logs, core.as_ref())
                && self.verify_core_ready(
                    stop,
                    &mut core,
                    ReadyCheck {
                        paths: &paths,
                        core: active_core,
                        settings: &settings,
                        status: &mut status,
                        logs: &logs,
                        log_offset: core_log_mark,
                        tun_baseline: tun_baseline.clone(),
                        tun_healed,
                        budget: None,
                    },
                );
            if ready {
                ledger.tun(TunPhase::Healthy, "verify-ok", &logs.watcher);
                if let Err(err) = lease.activate() {
                    logs.guard(&format!("activating the lease failed: {err}"));
                }
                status.lease_phase = lease.phase().as_str().to_string();
                status.controller = true;
                status.health = true;
                status.service = "running".to_string();
                status.recovery_blocked = false;
                status.recovery_blocked_reason.clear();
                logs.guard(&format!(
                    "core {} answered on the controller port and the TUN adapter is up",
                    core.as_ref().map_or(0, CoreProcess::pid)
                ));
            } else {
                if core.is_some() {
                    // Alive but not carrying: the verifier already wrote the reason, the ledger records the state.
                    ledger.tun(TunPhase::NotServing, "verify-failed", &logs.watcher);
                }
                // H1: a fresh install or an old config migrated onto the fork default must not be left broken.
                // Roll back to mihomo through the existing switch-rollback chain and say so in the UI.
                if let Some(target) = default_core_rollback_needed(loaded.core_origin, active_core) {
                    let detail = if status.service == TUN_START_FAILED {
                        format!("tun-start-failed: {}", status.last_error)
                    } else if !status.recovery_blocked_reason.is_empty() {
                        status.recovery_blocked_reason.clone()
                    } else {
                        "boot-verify-failed".to_string()
                    };
                    let reason = if detail.is_empty() { "boot-verify-failed".to_string() } else { detail };
                    logs.watcher
                        .write_line(&default_core_rollback_evidence_line(active_core, target, &reason))
                        .ok();
                    ledger.tun(TunPhase::NotServing, "default-core-boot-rollback", &logs.watcher);
                    self.rollback_core_switch(
                        &paths,
                        &settings,
                        target,
                        None,
                        &mut status,
                        &logs,
                        &mut core,
                        stop,
                        &mut tun_baseline,
                        &mut tun_healed,
                        &mut ledger,
                        &reason,
                    );
                    active_core = target;
                    audit.set_core(target);
                    status.core_kind = target.as_str().to_string();
                    if status.health {
                        // Only the successful rollback gets the "已回退 mihomo" notice; a failed rollback
                        // keeps rollback_core_switch's own error so it cannot look like a clean degrade.
                        status.last_error = default_core_rollback_notice(target, &reason);
                        status.service = "running".to_string();
                        ledger.tun(TunPhase::Healthy, "default-core-rollback-ok", &logs.watcher);
                    }
                }
            }
        } else {
            // Standby is a real state, not a failure: the service holds the lease, publishes, and carries
            // nothing. `health` stays false because no tunnel exists — the audit block is the explanation,
            // and the window reads it instead of guessing from this flag.
            if let Err(err) = lease.activate() {
                logs.guard(&format!("activating the lease failed: {err}"));
            }
            status.lease_phase = lease.phase().as_str().to_string();
            status.controller = false;
            status.health = false;
            status.service = "running".to_string();
            status.recovery_blocked = false;
            status.recovery_blocked_reason.clear();
            audit.mirror(&mut status);
            self.publish(&paths, &mut status, &logs);
            // R2/L1: standby is a tunnel state too, and it must be visible in the log — "no TUN line at all"
            // would read as "the service never decided". Same-state repeats are written here on purpose: the
            // gate runs once per start, and the tier is what the reader wants from the line.
            let tier = status
                .audit
                .last
                .as_ref()
                .and_then(|report| report.tier)
                .map_or("none", |tier| tier.as_str());
            // v6.1.1: a hit on the network pre-gate is not the audit's standby. Naming the gate that held the
            // machine is what lets the operator tell "waiting for the upstream" from "the other TUN is still
            // holding the pool", which look identical in the state alone.
            let gate = if status.takeover.reason.is_empty() { "audit-standby" } else { "net-pregate" };
            logs.watcher
                .write_line(&evidence::line(
                    "tun-state",
                    &[
                        ("to", TunPhase::NotStarted.as_str()),
                        ("reason", gate),
                        ("tier", tier),
                    ],
                ))
                .ok();
            if gate == "net-pregate" {
                logs.guard(&format!("network pre-gate: standing by without a TUN ({})", status.takeover.reason));
            } else {
                logs.guard(&format!(
                    "audit gate: standing by without a TUN (state {})",
                    if status.audit.state.is_empty() { "checking" } else { &status.audit.state }
                ));
            }
        }
        // Remember when a start ended in a TUN failure, so a recovery asked for seconds later does not spawn
        // straight back into the same wall.
        let mut last_tun_fail = (status.service == TUN_START_FAILED).then(Instant::now);

        // K5: on boot, if the core is healthy and the persisted intent is takeover, publish the taken-over
        // state with the boot verify as evidence; otherwise restore once on the first loop tick.
        let mut live_sampler = LiveSampler::default();
        let mut boot_restore_pending = false;
        if boot_intent.as_ref().is_some_and(|i| i.word() == "takeover") {
            if status.health {
                let stamp = local_stamp();
                status.takeover.set_state(TakeoverState::TakenOver, &stamp);
                status.takeover.verify = "ok".to_string();
                status.takeover.verify_at = stamp.clone();
                status.takeover.reason.clear();
                status.takeover.step(format!("boot-restore: verify ok · {stamp}"));
                self.takeover_line(&logs, "enter", &[("source", "boot"), ("result", "restored")]);
                self.takeover_line(&logs, "result", &[("result", "ok"), ("verify", "ok"), ("source", "boot")]);
                self.publish(&paths, &mut status, &logs);
            } else {
                boot_restore_pending = true;
            }
        }

        // j4.8 (K3.3/K6.4): the book that carries the two timers and the report the current offer was computed
        // from. The declined devices live **in memory only** — a rejection is "not this time", never a setting:
        // a restart (or the manual 重新申请 entry) is a new chance to ask.
        let mut kill_book = KillBook::load(&paths.kill_state_file());
        let mut kill_declined: Vec<String> = Vec::new();
        let mut kill_offer_from: Option<String> = None;
        // 3rd rectification: the two log gates that keep repeated heartbeats out of `watcher.log`.
        let mut kill_classify_log = kill_foreign::ClassifyLog::default();
        let mut kill_skip_log = kill_foreign::SkipLog::default();

        let mut next_tick = Instant::now();
        let mut next_sample = Instant::now();
        loop {
            if stop.load(Ordering::SeqCst) {
                break;
            }

            // 0. A user-consented patch (J4) is consumed exactly once. The window writes
            //    `patch-request.json` only from an explicit button, so silence here is the default (J6/U6).
            if let Some(request) = audit_runner::take_request(&paths.patch_request_file(), &logs.watcher) {
                self.handle_patch(
                    &paths,
                    &settings,
                    active_core,
                    &mut status,
                    &logs,
                    &mut audit,
                    &mut core,
                    stop,
                    &mut tun_baseline,
                    &mut tun_healed,
                    &mut ledger,
                    &request,
                );
                last_tun_fail = (status.service == TUN_START_FAILED).then(Instant::now);
                self.publish(&paths, &mut status, &logs);
            }

            // 0b. j4.8's answer (I1 wiring of the 2.3.2 grant), consumed exactly once. Same contract as the
            //     patch request: the window writes this file only from an explicit button, so "no file" means
            //     "no consent" and nothing runs.
            if let Some(request) = take_kill_request(&paths.kill_request_file()) {
                self.handle_kill(
                    &paths,
                    &settings,
                    active_core,
                    &mut status,
                    &logs,
                    &mut audit,
                    &mut core,
                    stop,
                    &mut tun_baseline,
                    &mut tun_healed,
                    &mut ledger,
                    &mut kill_book,
                    &mut kill_declined,
                    &request,
                );
                last_tun_fail = (status.service == TUN_START_FAILED).then(Instant::now);
                kill_offer_from = None;
                // K4: a consented strong-kill already performed the takeover. Reflect its result in the
                // takeover state so the two entries never disagree; a refusal cancels the pending takeover.
                if status.takeover.intent == "takeover" {
                    let stamp = local_stamp();
                    match status.audit.kill.result.as_str() {
                        "ok" if status.health => {
                            status.takeover.set_state(TakeoverState::TakenOver, &stamp);
                            status.takeover.verify = "ok".to_string();
                            status.takeover.verify_at = stamp.clone();
                            status.takeover.reason.clear();
                            status.takeover.step("kill-gate: approved and taken over");
                            self.takeover_line(&logs, "result", &[("result", "ok"), ("verify", "ok"), ("source", "kill-approved")]);
                        }
                        "refused" if request.decision_word() == "rejected" => {
                            status.takeover.set_state(TakeoverState::Standby, &stamp);
                            status.takeover.intent = "release".to_string();
                            status.takeover.reason = "强杀已拒绝，主动接管取消".to_string();
                            status.takeover.step("kill-gate: 拒绝，接管取消");
                            takeover_io::save_intent(&paths, "release", "gui", &stamp);
                            self.takeover_line(&logs, "result", &[("result", "refused"), ("reason", "kill-declined")]);
                        }
                        other if !other.is_empty() => {
                            status.takeover.set_state(TakeoverState::Standby, &stamp);
                            status.takeover.intent = "release".to_string();
                            status.takeover.reason = format!("强杀后接管未完成：{other}");
                            status.takeover.step(format!("kill-gate: {other}"));
                            takeover_io::save_intent(&paths, "release", "gui", &stamp);
                            self.takeover_line(&logs, "result", &[("result", "failed"), ("reason", other)]);
                        }
                        _ => {}
                    }
                }
                self.publish(&paths, &mut status, &logs);
            }

            // 0c. K1/K2: one-shot active takeover/release request. The window only writes the intent;
            //     heal, spawn, verify, 30 s rollback and release all belong to the service.
            if let Some(request) = takeover_io::take_request(&paths.takeover_request_file()) {
                self.handle_takeover(
                    &paths,
                    &settings,
                    active_core,
                    &mut status,
                    &logs,
                    &mut audit,
                    &mut core,
                    stop,
                    &mut tun_baseline,
                    &mut tun_healed,
                    &mut ledger,
                    &mut live_sampler,
                    &request,
                );
                last_tun_fail = (status.service == TUN_START_FAILED).then(Instant::now);
                self.publish(&paths, &mut status, &logs);
            }

            // 0d. K5: one restore attempt on boot when the persisted intent is takeover.
            if boot_restore_pending {
                boot_restore_pending = false;
                let request = TakeoverIntent {
                    intent: "takeover".to_string(),
                    requested_by: "boot".to_string(),
                    ..Default::default()
                };
                self.handle_takeover(
                    &paths,
                    &settings,
                    active_core,
                    &mut status,
                    &logs,
                    &mut audit,
                    &mut core,
                    stop,
                    &mut tun_baseline,
                    &mut tun_healed,
                    &mut ledger,
                    &mut live_sampler,
                    &request,
                );
                last_tun_fail = (status.service == TUN_START_FAILED).then(Instant::now);
                self.publish(&paths, &mut status, &logs);
            }

            // 0.5 A core-switch request (N1) is a service-layer action: it owns the stop, heal, spawn,
            //     verify and automatic rollback. Nothing in the GUI touches adapters or processes.
            if let Some(request) = take_core_switch_request(&paths.core_switch_request_file()) {
                self.handle_core_switch(
                    &paths,
                    &settings,
                    &mut active_core,
                    &mut status,
                    &logs,
                    &mut core,
                    stop,
                    &mut tun_baseline,
                    &mut tun_healed,
                    &mut ledger,
                    &request,
                );
                last_tun_fail = (status.service == TUN_START_FAILED).then(Instant::now);
                self.publish(&paths, &mut status, &logs);
            }

            // 1. A dead core is a fact, not a retry loop: say so and stay honest until a recovery is asked for.
            if let Some(running) = core.as_ref() {
                if !running.is_running() {
                    let code = running.exit_code().map_or_else(|| "unknown".to_string(), |c| c.to_string());
                    let pid = running.pid();
                    logs.guard(&format!("core {pid} exited unexpectedly (code {code})"));
                    status.mihomo_pid = 0;
                    status.controller = false;
                    status.health = false;
                    status.service = "recovery-required".to_string();
                    status.recovery_blocked = true;
                    status.recovery_blocked_reason = format!("core process exited with code {code}");
                    status.last_error = status.recovery_blocked_reason.clone();
                    core = None;
                    ledger.tun(TunPhase::NotServing, "core-exited", &logs.watcher);
                    self.publish(&paths, &mut status, &logs);
                }
            }

            // 2. A recovery request is consumed exactly once, whether or not it can be honoured.
            if let Some(request) = take_recovery_request(&paths.recovery_request_file()) {
                if settings.audit.is_enabled() && core.is_none() && status.audit.is_active() {
                    // T2.1 (2.3.1, option b): in standby this entry **is** the patch chain, never a spawn. 2.3.0
                    // let a `leak-found` state fall through to a core start, so one button carried two
                    // meanings: "recover the tunnel" in an audit-off install, "take over against J1" in a
                    // standby one. The window now shows the补位 button instead; this line is the safety net
                    // for a request written by an older window.
                    // Service-side twin of the window's gate: a v4-only tunnel cannot clear a v6 leak, so j4.1
                    // is not listed there either (2.3.1 field, 07:43: takeover → same p2 leak → rollback).
                    let patchable = status.audit.patchable_when(settings.ip.ipv6);
                    let patchable_word = if patchable.is_empty() { "none".to_string() } else { patchable.join(",") };
                    logs.watcher
                        .write_line(&evidence::line(
                            "recovery",
                            &[
                                ("phase", "redirect"),
                                ("reason", "audit-standby"),
                                ("audit-state", &audit_state_word(&status)),
                                ("patchable", &patchable_word),
                                ("requested-by", if request.requested_by.is_empty() { "unknown" } else { &request.requested_by }),
                            ],
                        ))
                        .ok();
                    logs.guard(
                        "recovery requested while the audit holds the machine in standby; nothing was spawned — the audit's patch entry is the only takeover",
                    );
                    continue;
                }
                logs.guard(&format!(
                    "recovery requested by {} at {}",
                    if request.requested_by.is_empty() { "unknown" } else { &request.requested_by },
                    if request.requested_at.is_empty() { "unknown" } else { &request.requested_at }
                ));
                // T2.4: the audit's state when the recovery began, so "what did the table say before the
                // takeover" is recoverable from the log alone.
                logs.watcher
                    .write_line(&evidence::line(
                        "recovery",
                        &[
                            ("phase", "enter"),
                            ("audit-state", &audit_state_word(&status)),
                            ("audit-tier", &audit_tier_word(&status)),
                        ],
                    ))
                    .ok();
                status.recovery_requested_at = request.requested_at.clone();
                if let Some(mut old) = core.take() {
                    let pid = old.pid();
                    old.terminate();
                    logs.guard(&format!("core {pid} stopped for recovery"));
                }
                status.recovery_blocked = true;
                status.recovery_blocked_reason = "recovery in progress".to_string();
                self.publish(&paths, &mut status, &logs);
                // A start that failed seconds ago must not be answered with another spawn into the same wall:
                // the leftover device needs time to unload before a retry can mean anything, and the field log
                // shows five spawns 20 s apart all dying on the same "file already exists".
                if let Some(failed_at) = last_tun_fail {
                    let cooling = RECOVERY_COOLDOWN.saturating_sub(failed_at.elapsed());
                    if !cooling.is_zero() {
                        logs.guard(&format!(
                            "recovery cooling down for {:.1} s after the last TUN failure",
                            cooling.as_secs_f32()
                        ));
                        // R2/L6: the cooldown's two ends are evidence — a start that is asked for and delayed
                        // must be distinguishable from one that never happened.
                        logs.watcher
                            .write_line(&evidence::line(
                                "recovery",
                                &[
                                    ("phase", "cooldown-enter"),
                                    ("wait_ms", &cooling.as_millis().to_string()),
                                    ("since-tun-fail", &failed_at.elapsed().as_millis().to_string()),
                                ],
                            ))
                            .ok();
                        sleep_unless_stopped(cooling, stop);
                        logs.watcher
                            .write_line(&evidence::line("recovery", &[("phase", "cooldown-exit")]))
                            .ok();
                    }
                }
                let heal = self.heal_before_start(&paths, &settings, &logs, "recovery", active_core);
                let (tun_baseline, tun_healed) = (heal.baseline, heal.healed);
                core = match heal.blocked {
                    Some(reason) => {
                        ledger.tun(TunPhase::StartRefused, "heal-blocked-recovery", &logs.watcher);
                        self.record_tun_failure(&paths, &mut status, &logs, reason);
                        None
                    }
                    None => {
                        ledger.tun(TunPhase::Starting, "recovery-core-spawn", &logs.watcher);
                        let spawned = self.start_core(&paths, &mut status, &logs, &mut ledger, active_core);
                        if spawned.is_none() {
                            ledger.tun(TunPhase::NotServing, "core-did-not-start", &logs.watcher);
                        }
                        spawned
                    }
                };
                let core_log_mark = core_proc::log_size(paths.root());
                let ready = core.is_some()
                    && self.wait_for_controller(&paths, stop, &mut status, &logs, core.as_ref())
                    && self.verify_core_ready(
                        stop,
                        &mut core,
                        ReadyCheck {
                            paths: &paths,
                            core: active_core,
                            settings: &settings,
                            status: &mut status,
                            logs: &logs,
                            log_offset: core_log_mark,
                            tun_baseline,
                            tun_healed,
                            budget: None,
                        },
                    );
                if ready {
                    ledger.tun(TunPhase::Healthy, "verify-ok", &logs.watcher);
                    status.controller = true;
                    status.health = true;
                    status.service = "running".to_string();
                    status.recovery_blocked = false;
                    status.recovery_blocked_reason.clear();
                    logs.guard("recovery finished: controller answered and the TUN adapter is up");
                    // T2.4: the traffic path changed (a tunnel now carries it), so the table measured without
                    // one is no longer evidence about this machine. Say so, and ask for a re-check under the
                    // new path instead of leaving the old result standing.
                    logs.watcher
                        .write_line(&evidence::line(
                            "recovery",
                            &[("phase", "exit"), ("result", "ok"), ("reexamine", "recovery-recheck")],
                        ))
                        .ok();
                    audit.request_recheck("recovery-took-over", &logs.watcher);
                } else if core.is_some() {
                    ledger.tun(TunPhase::NotServing, "verify-failed", &logs.watcher);
                    logs.watcher
                        .write_line(&evidence::line(
                            "recovery",
                            &[("phase", "exit"), ("result", "failed"), ("detail", "verify-failed")],
                        ))
                        .ok();
                } else {
                    logs.watcher
                        .write_line(&evidence::line(
                            "recovery",
                            &[("phase", "exit"), ("result", "failed"), ("detail", "no-core")],
                        ))
                        .ok();
                }
                last_tun_fail = (status.service == TUN_START_FAILED).then(Instant::now);
            }

            // 3. The heartbeat, and with it the hotspot debounce: two ticks to yield the tunnel, five to
            //    take it back. Both are counted in heartbeats, so the wall-clock delay follows `tick`.
            if Instant::now() >= next_tick {
                // The live facts first, the hotspot second: yielding the tunnel is what sets `adapter` to
                // false in hotspot mode, and an observation taken afterwards must not argue with it.
                if live.observe(&paths, &settings, &mut status, active_core) {
                    logs.guard(&format!(
                        "config/localegress.json changed on disk; live state re-read: preset {}, upstream {}",
                        status.preset, status.active_upstream
                    ));
                }
                hotspot.tick(&mut status, &logs);
                // A running core whose tunnel went away is not healthy, whatever the controller says. The
                // `adapter` flag in this same snapshot is the measurement (live.observe just took it), so
                // this costs no extra IO; it lifts again by itself when the adapter comes back. A standby
                // service that never spawned a core stays unhealthy even if a TUN with our name is already
                // up (e.g. another instance, or a leftover adapter): an adapter alone is not a live tunnel.
                if core.is_some() && status.service == "running" && settings.tun.enabled && !status.hotspot_compat {
                    status.health = status.adapter;
                }
                self.tick_follow(&paths, &mut follow, &mut status, &logs);
                // The audit rides the heartbeat: one manual request, one upstream change, one expiry — all
                // merged by its own debounce, so a flapping upstream cannot write a report per second.
                if settings.audit.is_enabled() {
                    // G1: the live core, not the boot-time settings cache, decides the P7 label and pool.
                    audit.set_core(CoreKind::from_str_lossy(&status.core_kind));
                    let fingerprint = audit_runner::fingerprint(&status);
                    let base = status.clone();
                    let publish_audit = |state: &le_core::audit::AuditStatus| {
                        let mut snap = base.clone();
                        snap.audit = state.clone();
                        self.publish(&paths, &mut snap, &logs);
                    };
                    audit.tick(&paths, &settings, &logs.watcher, &fingerprint, &publish_audit);
                    audit.mirror(&mut status);
                    // j4.8: the offer is recomputed once per finished report (K2.5), and the classification is
                    // only paid for when there is something to classify — a passing table costs no PowerShell.
                    let patching = audit.patching;
                    self.refresh_kill(
                        &paths,
                        &settings,
                        active_core,
                        &mut audit,
                        &logs,
                        core.is_some(),
                        patching,
                        &kill_book,
                        &kill_declined,
                        &mut kill_classify_log,
                        &mut kill_skip_log,
                        &mut kill_offer_from,
                    );
                    audit.mirror(&mut status);
                }
                self.publish(&paths, &mut status, &logs);
                next_tick = Instant::now() + self.cfg.tick;
            }

            // M5: one real controller beat per second while taken-over; standby publishes no live numbers.
            if Instant::now() >= next_sample {
                next_sample = Instant::now() + live::SAMPLE_PERIOD;
                if status.takeover.taken_over() && status.health && core.is_some() {
                    live_sampler.sample(&paths, &settings, &mut status, stop, active_core);
                } else {
                    live_sampler.standby(&mut status);
                }
            }

            sleep_unless_stopped(self.cfg.poll, stop);
        }

        hotspot.shutdown(&mut status, &logs);
        self.stop(paths, &settings, active_core, &mut lease, core, &mut status, &logs, &mut ledger)
    }

    /// The Wintun inventory j4.8 reads: every device classified `own` / `foreign` / `unknown` from the PnP
    /// table, the foreign-core count and the default-route table. One call site, so the card's list and the
    /// offer's gate can never be built from two different readings.
    fn foreign_inventory(
        &self,
        paths: &AppPaths,
        settings: &LocalEgressConfig,
        active_core: CoreKind,
        core_running: bool,
    ) -> Vec<le_core::audit::KillCandidate> {
        let our_name = expected_tun_adapter_name_for(settings, active_core);
        let foreign_holders: usize = tun_heal::core_holders(paths.root())
            .into_iter()
            .filter(|holder| holder.foreign)
            .count();
        let devices = kill_foreign::list_wintun_devices().unwrap_or_default();
        let default_indexes = kill_foreign::default_route_indexes();
        kill_foreign::classify(&devices, &our_name, core_running, foreign_holders, &default_indexes)
    }

    /// j4.8 (K2/K6): decide whether a strong-kill may be offered, and publish the offer for the window.
    ///
    /// Called once per finished report. The classification costs two PowerShell calls, so it is only made when
    /// a trigger leak exists — a passing or upstream-down table never pays for it. Both log lines are written
    /// **per change** (`ClassifyLog` / `SkipLog`): the 09:33 field log repeated the same block every heartbeat,
    /// which Muse cannot read as evidence (3rd rectification).
    #[allow(clippy::too_many_arguments)]
    fn refresh_kill(
        &self,
        paths: &AppPaths,
        settings: &LocalEgressConfig,
        active_core: CoreKind,
        audit: &mut AuditRuntime,
        logs: &Logs,
        core_running: bool,
        patching: bool,
        book: &KillBook,
        declined: &[String],
        classify_log: &mut kill_foreign::ClassifyLog,
        skip_log: &mut kill_foreign::SkipLog,
        offer_from: &mut Option<String>,
    ) {
        if !settings.audit.is_enabled() {
            audit.status.kill = le_core::audit::KillStatus::default();
            classify_log.clear();
            skip_log.clear();
            return;
        }
        // An execution owns the block until it closes it (K4); a report arriving mid-kill must not rewrite it.
        if audit.status.kill.state == "executing" {
            return;
        }
        let report_id = audit.status.last.as_ref().map(|report| report.id.to_string()).unwrap_or_default();
        let trigger = audit.status.kill_trigger_leaks();
        if trigger.is_empty() {
            // Nothing to kill for. A finished result stays readable until the next report, but the offer is gone.
            let keep_result = audit.status.kill.result.clone();
            // 6.0.1 (2026-12-31 field): the inventory is published even when no offer is open. The window used to
            // read "本轮还没有设备盘点" on a machine whose overview said "another TUN is answering our lookups", so
            // the operator saw a dead entry. Classifying is two PowerShell calls; it is paid only when the round
            // actually found a leak, never on a clean round.
            let inventory = if audit.status.leaks() > 0 {
                self.foreign_inventory(paths, settings, active_core, core_running)
            } else {
                Vec::new()
            };
            if keep_result.is_empty() {
                audit.status.kill = le_core::audit::KillStatus { candidates: inventory, ..Default::default() };
            } else {
                audit.status.kill.state = "done".to_string();
                audit.status.kill.skip_reason = "no-leak".to_string();
                audit.status.kill.device.clear();
                audit.status.kill.device_name.clear();
                audit.status.kill.candidates = inventory;
            }
            *offer_from = None;
            classify_log.clear();
            skip_log.clear();
            return;
        }
        let trigger_word = le_core::audit::kill_trigger_word(&trigger);
        if report_id.is_empty() {
            return;
        }
        if offer_from.as_deref() == Some(report_id.as_str()) && audit.status.kill.state == "offered" {
            return;
        }

        let now = now_ms();
        let candidates = self.foreign_inventory(paths, settings, active_core, core_running);
        // 3rd rectification (2026-12-29): the field log repeated the same three `kill-classify` rows and the same
        // `kill-skip` line every ~3 seconds. A row is now written when a device's class/evidence/status changes,
        // once when a node disappears, and never otherwise.
        let (changed, gone) = classify_log.diff(&candidates);
        for candidate in changed {
            logs.watcher
                .write_line(&evidence::line(
                    "kill-classify",
                    &[
                        ("device", &candidate.friendly_name),
                        ("instance", &candidate.instance_id),
                        ("class", &candidate.class),
                        ("evidence", if candidate.evidence.is_empty() { "none" } else { &candidate.evidence }),
                        ("carries-default", if candidate.carries_default { "1" } else { "0" }),
                    ],
                ))
                .ok();
        }
        for (instance, name) in gone {
            logs.watcher
                .write_line(&evidence::line(
                    "kill-classify",
                    &[
                        ("device", &name),
                        ("instance", &instance),
                        ("class", "gone"),
                        ("evidence", "node-removed"),
                    ],
                ))
                .ok();
        }

        // The offer can only name a device whose adapter carries the leak's path (3rd rectification):
        // `0.0.0.0/0` on its ifIndex, and `foreign` from two positive evidence classes.
        let on_path: Vec<&le_core::audit::KillCandidate> = candidates
            .iter()
            .filter(|candidate| candidate.class == "foreign" && candidate.carries_default)
            .collect();
        let off_path = candidates
            .iter()
            .filter(|candidate| candidate.class == "foreign" && !candidate.carries_default)
            .count();
        let key_of = |candidate: &le_core::audit::KillCandidate| {
            format!("{}|{}", kill_foreign::fingerprint(&candidate.friendly_name), trigger_word)
        };
        let eligible: Vec<&le_core::audit::KillCandidate> = on_path
            .iter()
            .copied()
            .filter(|candidate| !kill_foreign::protected_from_removal(&candidate.friendly_name))
            .filter(|candidate| {
                !declined.contains(&key_of(candidate)) && !book.capped(&candidate.friendly_name, now)
            })
            .collect();
        let silenced = !on_path.is_empty()
            && eligible.is_empty()
            && on_path.iter().all(|candidate| declined.contains(&key_of(candidate)));
        let capped = !on_path.is_empty() && eligible.is_empty() && !silenced;

        let upstream_down = audit
            .status
            .last
            .as_ref()
            .and_then(|report| report.tier)
            .map(|tier| tier == le_core::audit::AuditTier::UpstreamDown)
            .unwrap_or(false);
        let gate = le_core::audit::KillGate {
            trigger_leaks: trigger.clone(),
            foreign_devices: eligible.len(),
            foreign_off_path: off_path,
            upstream_up: !upstream_down,
            patching,
            cooling: book.cooling(now),
            capped,
            silenced,
        };
        let restore = audit.status.kill.restore;
        let mut next = le_core::audit::KillStatus {
            trigger: trigger_word.clone(),
            trigger_evidence: trigger_evidence(&audit.status, &trigger),
            carry_v6: settings.ip.ipv6,
            restore,
            candidates: candidates.clone(),
            ..Default::default()
        };
        match le_core::audit::kill_decision(&gate) {
            le_core::audit::KillDecision::Offer => {
                let pool: Vec<le_core::audit::KillCandidate> =
                    eligible.iter().map(|candidate| (*candidate).clone()).collect();
                let chosen = le_core::audit::kill_offer_target(&pool)
                    .cloned()
                    .unwrap_or_else(|| pool[0].clone());
                next.state = "offered".to_string();
                next.since = local_stamp();
                next.device = chosen.instance_id.clone();
                next.device_name = chosen.friendly_name.clone();
                next.device_class = chosen.class.clone();
                next.evidence = chosen.evidence.clone();
                next.applied_this_hour = book.applied_this_hour(&chosen.friendly_name, now);
                next.limit_this_hour = kill_foreign::CAP_PER_HOUR as u32;
                logs.watcher
                    .write_line(&evidence::line(
                        "kill-offer",
                        &[
                            ("device", &chosen.friendly_name),
                            ("instance", &chosen.instance_id),
                            ("trigger", &trigger_word),
                            ("gate", "open"),
                            ("carry-v6", if settings.ip.ipv6 { "1" } else { "0" }),
                        ],
                    ))
                    .ok();
            }
            le_core::audit::KillDecision::Skip(reason) => {
                next.state = "skipped".to_string();
                next.since = local_stamp();
                next.skip_reason = reason.to_string();
                next.applied_this_hour = 0;
                next.limit_this_hour = kill_foreign::CAP_PER_HOUR as u32;
                // One line per changed skip state — the field log wrote the same `no-foreign-device` row every
                // heartbeat, which is not evidence (3rd rectification).
                let signature = format!(
                    "{reason}|{trigger_word}|{}|{}|{}",
                    on_path.len(),
                    off_path,
                    eligible.len()
                );
                if skip_log.changed(&signature) {
                    logs.watcher
                        .write_line(&evidence::line(
                            "kill-skip",
                            &[
                                ("reason", reason),
                                ("trigger", &trigger_word),
                                ("foreign", &on_path.len().to_string()),
                                ("off-path", &off_path.to_string()),
                            ],
                        ))
                        .ok();
                }
            }
        }
        audit.status.kill = next;
        *offer_from = Some(report_id);
    }

    /// j4.8 (K4/K5): execute a consented kill, or record a refusal/restore. Never reached without a request
    /// file, which the window writes only from an explicit button (K3.1).
    ///
    /// The order is the package's: snapshot → re-classify → `kill-apply` → remove (≤2 attempts) → `kill-exec` →
    /// takeover → per-item re-check → `kill-result`. Every exit that changed the machine leaves `restore=true`.
    #[allow(clippy::too_many_arguments)]
    fn handle_kill(
        &self,
        paths: &AppPaths,
        settings: &LocalEgressConfig,
        active_core: CoreKind,
        status: &mut StatusSnapshot,
        logs: &Logs,
        audit: &mut AuditRuntime,
        core: &mut Option<CoreProcess>,
        stop: &AtomicBool,
        tun_baseline: &mut Option<TunnelId>,
        tun_healed: &mut bool,
        ledger: &mut Ledger,
        book: &mut KillBook,
        declined: &mut Vec<String>,
        request: &KillRequest,
    ) {
        let decision = request.decision_word().to_string();
        let by = if request.requested_by.trim().is_empty() {
            "unknown".to_string()
        } else {
            request.requested_by.clone()
        };
        let requested_device = request.device.trim().to_string();
        let device_name = request.device_name.trim().to_string();
        logs.watcher
            .write_line(&evidence::line(
                "kill-decision",
                &[
                    ("item", "j4.8"),
                    ("decision", if decision.is_empty() { "empty" } else { &decision }),
                    ("by", &by),
                    ("device", if device_name.is_empty() { "-" } else { &device_name }),
                ],
            ))
            .ok();

        let publish_with = |status: &StatusSnapshot, audit: &AuditRuntime, logs: &Logs| {
            let mut snap = status.clone();
            audit.mirror(&mut snap);
            self.publish(paths, &mut snap, logs);
        };

        match decision.as_str() {
            "rejected" => {
                // K3.3: this device + this leak fingerprint is not offered again **in this session** — the record
                // is memory only, so a service restart asks again, and the card carries a manual 重新申请 entry
                // (review 1, 2026-12-29). The leak rows stay: the operator said "not this", not "the leak is fine".
                let trigger = le_core::audit::kill_trigger_word(&audit.status.kill_trigger_leaks());
                record_kill_refusal(declined, &device_name, &trigger);
                audit.status.kill.state = "skipped".to_string();
                audit.status.kill.skip_reason = "silenced".to_string();
                audit.status.kill.since = local_stamp();
                audit.status.kill.device.clear();
                audit.status.kill.device_name.clear();
                logs.guard("j4.8 declined: this device will not be offered again for this leak until the service restarts or the operator asks again");
                publish_with(status, audit, logs);
                return;
            }
            "reoffer" => {
                // The manual entry (K3.3, review 1): forget this trigger's refusals and let the next heartbeat
                // decide again — through the same gate, so a cooling or capped device still says so.
                let trigger = le_core::audit::kill_trigger_word(&audit.status.kill_trigger_leaks());
                clear_kill_refusals(declined, &trigger);
                audit.status.kill = le_core::audit::KillStatus {
                    since: local_stamp(),
                    ..Default::default()
                };
                publish_with(status, audit, logs);
                logs.guard("j4.8 re-offer asked for: this leak's refusals are cleared for the session");
                return;
            }
            "restore" => {
                // K5.3: put this machine back where it was before the kill — which for us means "our core is
                // gone and our state is cleared". The other product's adapter is rebuilt by that product, not
                // by us: we removed a device, we cannot manufacture one.
                if let Some(mut old) = core.take() {
                    let pid = old.pid();
                    old.terminate();
                    logs.guard(&format!("kill restore: core {pid} terminated"));
                }
                status.controller = false;
                status.health = false;
                status.service = "running".to_string();
                status.mihomo_pid = 0;
                status.recovery_blocked = false;
                status.recovery_blocked_reason.clear();
                logs.watcher
                    .write_line(&evidence::line(
                        "kill-restore",
                        &[("by", &by), ("result", "ok"), ("phase", "exit")],
                    ))
                    .ok();
                audit.status.kill.state = "skipped".to_string();
                audit.status.kill.skip_reason = "restored".to_string();
                audit.status.kill.restore = false;
                audit.status.kill.result.clear();
                audit.status.kill.result_note.clear();
                audit.status.kill.since = local_stamp();
                audit.request_recheck("kill-restored", &logs.watcher);
                publish_with(status, audit, logs);
                logs.guard("j4.8 restore finished: our tunnel is stopped; the removed adapter belongs to the other product and it rebuilds it");
                return;
            }
            "approved" => {}
            _ => {
                // An unreadable or unknown decision is consumed and refused rather than guessed at (X8).
                audit.status.kill.state = "done".to_string();
                audit.status.kill.result = "refused".to_string();
                audit.status.kill.result_note = "the request carried no usable decision".to_string();
                logs.watcher
                    .write_line(&evidence::line(
                        "kill-result",
                        &[("item", "j4.8"), ("result", "refused"), ("note", "no-decision")],
                    ))
                    .ok();
                publish_with(status, audit, logs);
                return;
            }
        }

        // Only the device the service itself offered may be removed: a stale window cannot steer this at
        // something that was never classified (K1.4).
        if audit.status.kill.state != "offered"
            || requested_device.is_empty()
            || requested_device != audit.status.kill.device
        {
            audit.status.kill.state = "done".to_string();
            audit.status.kill.result = "refused".to_string();
            audit.status.kill.result_note = "no-offer-for-this-device".to_string();
            logs.watcher
                .write_line(&evidence::line(
                    "kill-result",
                    &[("item", "j4.8"), ("result", "refused"), ("note", "no-offer-for-this-device")],
                ))
                .ok();
            publish_with(status, audit, logs);
            return;
        }

        let offer_name = audit.status.kill.device_name.clone();
        let now = now_ms();
        audit.status.kill.state = "executing".to_string();
        audit.status.kill.since = local_stamp();
        audit.status.kill.result.clear();
        audit.status.kill.result_note.clear();
        audit.status.kill.recheck.clear();
        publish_with(status, audit, logs);

        // K4.1: what the machine looked like right before the removal, and K4.2: the device is still the one the
        // classification called foreign. Both in one line so the executor's decision is auditable alone.
        let foreign_holders: usize = tun_heal::core_holders(paths.root())
            .into_iter()
            .filter(|holder| holder.foreign)
            .count();
        let our_name = expected_tun_adapter_name_for(settings, active_core);
        let default_indexes = kill_foreign::default_route_indexes();
        let devices = kill_foreign::list_wintun_devices().unwrap_or_default();
        let candidates = kill_foreign::classify(
            &devices,
            &our_name,
            core.is_some(),
            foreign_holders,
            &default_indexes,
        );
        let still_foreign = candidates
            .iter()
            .find(|candidate| candidate.instance_id == requested_device && candidate.class == "foreign");
        logs.watcher
            .write_line(&evidence::line(
                "kill-apply",
                &[
                    ("item", "j4.8"),
                    ("device", &offer_name),
                    ("instance", &requested_device),
                    ("core", if core.is_some() { "running" } else { "none" }),
                    ("health", if status.health { "1" } else { "0" }),
                    ("audit-state", &audit_state_word(status)),
                    ("evidence", still_foreign.map(|c| c.evidence.as_str()).unwrap_or("gone")),
                ],
            ))
            .ok();
        let Some(still_foreign) = still_foreign else {
            audit.status.kill.state = "done".to_string();
            audit.status.kill.result = "refused".to_string();
            audit.status.kill.result_note = "device-no-longer-foreign".to_string();
            logs.watcher
                .write_line(&evidence::line(
                    "kill-result",
                    &[("item", "j4.8"), ("result", "refused"), ("note", "device-no-longer-foreign")],
                ))
                .ok();
            publish_with(status, audit, logs);
            return;
        };
        audit.status.kill.evidence = still_foreign.evidence.clone();

        // K4.3: removal, at most two attempts (V2). Nothing here touches a process — only the device node (X7).
        let mut removal = kill_foreign::Removal::default();
        for attempt in 1..=2u32 {
            removal = kill_foreign::remove_device_by_id(&requested_device);
            let code_word = removal.code.map(|code| code.to_string()).unwrap_or_else(|| "-".to_string());
            logs.watcher
                .write_line(&evidence::line(
                    "kill-exec",
                    &[
                        ("item", "j4.8"),
                        ("attempt", &attempt.to_string()),
                        ("device", &offer_name),
                        ("instance", &requested_device),
                        ("pnputil", &code_word),
                        ("gone", if removal.gone { "1" } else { "0" }),
                        ("waited", &removal.waited_ms.to_string()),
                    ],
                ))
                .ok();
            if removal.removed {
                break;
            }
        }
        // K4.4: "removed" is the PnP table's answer, asked again by the caller — the 2.2.15 lesson, where an
        // exit code said fine and the node was still there on the next spawn.
        if removal.removed && kill_foreign::device_present(&requested_device) == Some(true) {
            removal.removed = false;
            removal.gone = false;
            removal.output = "the device node is still in the PnP table".to_string();
        }
        if !removal.removed {
            // K5.1: the kill itself failed. Say so, keep the leak rows, and leave the restore entry reachable.
            book.record(&offer_name, now, "kill-failed");
            book.save(&paths.kill_state_file());
            audit.status.kill.state = "done".to_string();
            audit.status.kill.result = "kill-failed".to_string();
            audit.status.kill.result_note = tidy_text(&removal.output);
            audit.status.kill.restore = true;
            logs.watcher
                .write_line(&evidence::line(
                    "kill-result",
                    &[
                        ("item", "j4.8"),
                        ("result", "kill-failed"),
                        ("note", audit.status.kill.result_note.as_str()),
                    ],
                ))
                .ok();
            if let Some(mut old) = core.take() {
                old.terminate();
            }
            status.controller = false;
            status.health = false;
            status.mihomo_pid = 0;
            publish_with(status, audit, logs);
            logs.guard("j4.8: the device node did not go away; nothing was replaced and the restore entry is available");
            return;
        }

        // K4.3 (V5, the one line that changes if the answer changes): after the kill, take over with our own
        // tunnel. Same heal, same spawn, same verifier as a normal start.
        let started = self.apply_tun_patch(
            paths,
            settings,
            active_core,
            status,
            logs,
            core,
            stop,
            tun_baseline,
            tun_healed,
            ledger,
            "kill-j4.8",
        );
        let audit_base = status.clone();
        let audit_publish = |state: &le_core::audit::AuditStatus| {
            let mut snap = audit_base.clone();
            snap.audit = state.clone();
            self.publish(paths, &mut snap, logs);
        };
        // 6.0.2 field fix: the trigger set must be read from the report that opened this kill, **before** the
        // re-check replaces `audit.status.last`. Reading it afterwards read the re-check's own verdicts, so a
        // clean re-check (which is the success case) produced an empty trigger set, `!trigger.is_empty()` then
        // said "not cleared", and the takeover rolled itself back — the field report was
        // trigger=p7 with recheck `p2:untested,p5:pass,p7:pass` and a self-rollback.
        let mut trigger = audit.status.kill_trigger_leaks();
        if trigger.is_empty() {
            // The offer recorded the trigger word when the gate opened; it survives any report swap.
            trigger = audit
                .status
                .kill
                .trigger
                .split('+')
                .filter(|probe| matches!(*probe, "p2" | "p5" | "p7"))
                .map(str::to_string)
                .collect();
        }
        let recheck = if started {
            audit.recheck_after_kill(settings, &logs.watcher, &audit_publish)
        } else {
            String::new()
        };
        let cleared = kill_recovered(started, &trigger, &recheck);
        let (result, note) = if !started {
            (
                "rolled-back",
                "the kill removed the device but our tunnel did not come up, so nothing is carrying traffic",
            )
        } else if cleared {
            ("ok", "every triggering leak is gone after the takeover")
        } else {
            // K5.1/V3: a kill that only half worked is rolled back, whatever the numbers say — half-carrying is
            // the state that produced the worst reports in this project.
            ("rolled-back", "the takeover did not clear the triggering leaks; it was rolled back")
        };
        if started && !cleared {
            if let Some(mut old) = core.take() {
                let pid = old.pid();
                old.terminate();
                logs.guard(&format!("j4.8 rolled back: core {pid} terminated"));
            }
            status.controller = false;
            status.health = false;
            status.service = "running".to_string();
            status.mihomo_pid = 0;
            logs.watcher
                .write_line(&evidence::line(
                    "kill-rollback",
                    &[("item", "j4.8"), ("core", "terminated"), ("recheck", if recheck.is_empty() { "none" } else { &recheck })],
                ))
                .ok();
        }
        book.record(&offer_name, now, result);
        book.save(&paths.kill_state_file());
        audit.status.kill.state = "done".to_string();
        audit.status.kill.result = result.to_string();
        audit.status.kill.result_note = note.to_string();
        audit.status.kill.recheck = recheck.clone();
        audit.status.kill.restore = true;
        audit.status.kill.applied_this_hour = book.applied_this_hour(&offer_name, now);
        logs.watcher
            .write_line(&evidence::line(
                "kill-result",
                &[
                    ("item", "j4.8"),
                    ("result", result),
                    ("recheck", if recheck.is_empty() { "none" } else { &recheck }),
                    ("note", note),
                ],
            ))
            .ok();
        publish_with(status, audit, logs);
        logs.guard(&format!("j4.8 finished: {result} ({note})"));
    }

    // ---- K: active takeover state machine ----------------------------------------------------

    fn takeover_line(&self, logs: &Logs, event: &str, pairs: &[(&str, &str)]) {
        logs.watcher.write_line(&evidence::line(&format!("takeover-{event}"), pairs)).ok();
    }

    /// v5.1: SMHNR off while the tunnel is up.
    ///
    /// `DisableSmartNameResolution` is a **system policy**, so this is the only machine-wide write the takeover
    /// makes: the prior state is persisted first (`data/smhnr-backup.json`) and put back by
    /// [`Self::restore_parallel_dns`]. A failure is logged and never blocks the takeover — a machine whose
    /// policy key cannot be written still takes over, it just keeps leaking the parallel lookups.
    fn suppress_parallel_dns(&self, paths: &AppPaths, logs: &Logs, by: &str) {
        match le_core::win::dns_policy::suppress(&paths.smhnr_backup_file(), by) {
            Ok(outcome) => {
                logs.watcher
                    .write_line(&evidence::line(
                        "smhnr",
                        &[("action", "suppress"), ("result", outcome.word()), ("by", by)],
                    ))
                    .ok();
            }
            Err(err) => logs.guard(&format!("SMHNR suppression skipped: {err} (takeover continues)")),
        }
    }

    /// The symmetric half: put the resolver policy back exactly as it was. Idempotent, so release, rollback,
    /// stop and the boot sweep can all call it unconditionally.
    fn restore_parallel_dns(&self, paths: &AppPaths, logs: &Logs) {
        match le_core::win::dns_policy::restore(&paths.smhnr_backup_file()) {
            Ok(outcome) => {
                // `absent` is the common case and not worth a line of its own in the evidence stream.
                if !matches!(outcome, le_core::win::dns_policy::Restored::Absent) {
                    logs.watcher
                        .write_line(&evidence::line(
                            "smhnr",
                            &[("action", "restore"), ("result", outcome.word())],
                        ))
                        .ok();
                }
            }
            Err(err) => logs.guard(&format!("SMHNR restore failed: {err}")),
        }
    }

    /// 6.1.0: while a v4-only tunnel carries the machine, Windows must stop offering apps a public IPv6 path
    /// of its own — that is the `2409:8a50:…` connection that made Gemini skip the tunnel entirely while every
    /// v4 packet was going through it (`image_2720fe`).
    ///
    /// The block is one outbound firewall rule on `2000::/3` (global unicast). Loopback, link-local and
    /// unique-local — Tailscale's `fd7a:115c:a1e0::/48` included — are outside that prefix by construction, so
    /// nothing local is touched and no adapter binding is flipped (there is no binding state to get wrong).
    ///
    /// When the tunnel *does* carry v6 (`ip.ipv6=true`) there is nothing to block: the record says `off`, and
    /// the evidence line says why. A failure is a log line and a `failed:` record — never a blocked takeover,
    /// because the audit already names the v6 leak on its own.
    fn guard_public_ipv6(
        &self,
        settings: &LocalEgressConfig,
        status: &mut StatusSnapshot,
        logs: &Logs,
        by: &str,
    ) {
        if settings.ip.ipv6 {
            status.takeover.ipv6_guard = "off".to_string();
            logs.watcher
                .write_line(&evidence::line(
                    "ipv6-guard",
                    &[("action", "skip"), ("reason", "tunnel-carries-v6"), ("by", by)],
                ))
                .ok();
            return;
        }
        // 6.1.0 red line: a machine with no global IPv6 address has nothing to leak, so it gets no rule at all —
        // zero footprint on a v4-only host. Read from the adapter walk, never from a setting or a site list.
        if !le_core::win::ipv6_guard::public_v6_present() {
            status.takeover.ipv6_guard = "off".to_string();
            logs.watcher
                .write_line(&evidence::line(
                    "ipv6-guard",
                    &[("action", "skip"), ("reason", "no-public-v6"), ("by", by)],
                ))
                .ok();
            return;
        }
        match le_core::win::ipv6_guard::apply() {
            Ok(outcome) => {
                status.takeover.ipv6_guard = "blocked".to_string();
                status.takeover.step(format!("v6: {}", outcome.word()));
                logs.watcher
                    .write_line(&evidence::line(
                        "ipv6-guard",
                        &[
                            ("action", "apply"),
                            ("result", outcome.word()),
                            ("scope", le_core::win::ipv6_guard::PUBLIC_V6),
                            ("rule", le_core::win::ipv6_guard::RULE_NAME),
                            ("by", by),
                        ],
                    ))
                    .ok();
            }
            Err(err) => {
                status.takeover.ipv6_guard = format!("failed: {err}");
                status.takeover.step("v6: failed");
                logs.watcher
                    .write_line(&evidence::line(
                        "ipv6-guard",
                        &[("action", "apply"), ("result", "failed"), ("error", &err.to_string())],
                    ))
                    .ok();
                logs.guard(&format!("public-IPv6 block skipped: {err} (takeover continues)"));
            }
        }
    }

    /// The symmetric half: delete the rule by name. Idempotent, so release, rollback, stop and the boot sweep
    /// can all call it unconditionally; `absent` is the common case and stays out of the evidence stream.
    fn restore_public_ipv6(&self, status: &mut StatusSnapshot, logs: &Logs) {
        match le_core::win::ipv6_guard::clear() {
            Ok(outcome) => {
                status.takeover.ipv6_guard = "off".to_string();
                if !matches!(outcome, le_core::win::ipv6_guard::Cleared::Absent) {
                    status.takeover.step(format!("v6: {}", outcome.word()));
                    logs.watcher
                        .write_line(&evidence::line(
                            "ipv6-guard",
                            &[("action", "clear"), ("result", outcome.word())],
                        ))
                        .ok();
                }
            }
            Err(err) => {
                status.takeover.ipv6_guard = format!("failed: {err}");
                logs.guard(&format!("public-IPv6 block removal failed: {err}"));
            }
        }
    }

    /// 6.1.4: while the tunnel carries the machine, browsers must not keep resolving through a LAN
    /// router's private or link-local DNS server and bypass the TUN that way. The rule filters UDP/TCP 53
    /// only to the RFC 1918 / link-local ranges the TUN routes deliberately leave on-link; loopback, the
    /// tunnel's own resolver, overlay MagicDNS and public resolver traffic are outside that scope. A failure
    /// is logged and recorded as `failed:…`, never a blocked takeover.
    fn guard_dns_bypass(&self, status: &mut StatusSnapshot, logs: &Logs, by: &str) {
        match le_core::win::dns_guard::apply() {
            Ok(outcome) => {
                status.takeover.dns_guard = "blocked".to_string();
                status.takeover.step(format!("dns: {}", outcome.word()));
                let scope = le_core::win::dns_guard::shipped_scope();
                logs.watcher
                    .write_line(&evidence::line(
                        "dns-guard",
                        &[
                            ("action", "apply"),
                            ("result", outcome.word()),
                            ("scope", &scope),
                            ("port", le_core::win::dns_guard::DNS_PORT),
                            ("rule", le_core::win::dns_guard::RULE_NAME),
                            ("rule-tcp", le_core::win::dns_guard::RULE_NAME_TCP),
                            ("by", by),
                        ],
                    ))
                    .ok();
            }
            Err(err) => {
                status.takeover.dns_guard = format!("failed: {err}");
                status.takeover.step("dns: failed");
                let detail = err.to_string();
                logs.watcher
                    .write_line(&evidence::line(
                        "dns-guard",
                        &[("action", "apply"), ("result", "failed"), ("error", &detail)],
                    ))
                    .ok();
                logs.guard(&format!("DNS bypass block skipped: {err} (takeover continues)"));
            }
        }
    }

    /// The symmetric half of [`Self::guard_dns_bypass`]: delete every rule entry with our name. Idempotent,
    /// so release, rollback, stop and the boot sweep call it unconditionally.
    fn restore_dns_bypass(&self, status: &mut StatusSnapshot, logs: &Logs) {
        match le_core::win::dns_guard::clear() {
            Ok(outcome) => {
                status.takeover.dns_guard = "off".to_string();
                if !matches!(outcome, le_core::win::dns_guard::Cleared::Absent) {
                    status.takeover.step(format!("dns: {}", outcome.word()));
                    logs.watcher
                        .write_line(&evidence::line(
                            "dns-guard",
                            &[("action", "clear"), ("result", outcome.word())],
                        ))
                        .ok();
                }
            }
            Err(err) => {
                status.takeover.dns_guard = format!("failed: {err}");
                logs.guard(&format!("DNS bypass block removal failed: {err}"));
            }
        }
    }

    /// K4: never bypass the strong-kill consent. The gate is the service's own `audit.kill` block — the same
    /// five-element offer and the same cooling / hourly cap / session refusal the window already shows.
    /// Read the three live facts the network pre-gate judges. Split out so the decision logic stays pure and
    /// a broken read degrades to "empty reading", which the gate treats as clear rather than as a false hit.
    fn gather_pregate(&self, active_core: CoreKind, settings: &LocalEgressConfig) -> PregateReadings {
        // The tunnel name this run's core is expected to create — not the raw config field, which still says
        // `Meta` under the fork while the adapter is `LocalEgress-TUN`.
        let ours = le_core::config::tun_device_name(active_core, &settings.tun);
        // The rival probe already skips the configured allow-list and Tailscale by description.
        let adapters = adapter::list().unwrap_or_default();
        let foreign_tun_device = adapter::rival_tunnels(&adapters, &ours, &[])
            .into_iter()
            .next()
            .map(|info| info.name.clone())
            .unwrap_or_default();
        let dns: Vec<(String, String)> = le_core::win::netinfo::dns_servers()
            .into_iter()
            .map(|(name, address)| (name, address.to_string()))
            .collect();
        // The winning internet route, read from the forwarding table: `route::default_route` asks
        // `GetBestRoute2` about `0.0.0.0`, which is the local host, not the default route, and answered with a
        // freshly created tunnel that held no routes at all on 2027-01-01.
        let default_route_device = route::internet_routes()
            .ok()
            .and_then(|rows| rows.into_iter().next())
            .and_then(|row| adapter::by_index(row.interface_index).ok().flatten())
            .map(|info| info.name)
            .unwrap_or_default();
        PregateReadings { ours, default_route_device, foreign_tun_device, dns }
    }

    /// v6.1.1: the read-only network pre-gate shared by the boot path and the takeover path.
    ///
    /// It reads three live facts — the rival-tun probe's finding, every up adapter's DNS resolver, and the
    /// interface holding the winning internet route — and hands them to [`pregate::decide`]. A hit means
    /// **standby**: no core is spawned, nothing foreign is touched, and `status.takeover.reason` carries the
    /// sentence the window shows. There is deliberately no switch to override it (user decision, v6.1.1).
    ///
    /// `None` means the machine is clear and the caller may proceed.
    fn net_pregate(
        &self,
        active_core: CoreKind,
        settings: &LocalEgressConfig,
        status: &mut StatusSnapshot,
        logs: &Logs,
        source: &str,
    ) -> Option<String> {
        // A hermetic lab run is a stub core against a temp root: the adapter table it would read belongs to
        // the real service on this machine, so its verdict would be about the host, not about the lab. Same
        // rule the adapter cleanup already follows. A lab that wants to exercise the gate hands in fixtures.
        if self.cfg.hermetic && self.cfg.pregate_readings.is_none() {
            status.takeover.step("pregate: skipped (hermetic-run)");
            self.takeover_line(
                logs,
                "step",
                &[("step", "pregate"), ("result", "skipped"), ("reason", "hermetic-run"), ("source", source)],
            );
            return None;
        }
        let readings = match self.cfg.pregate_readings.clone() {
            Some(fixture) => fixture,
            None => self.gather_pregate(active_core, settings),
        };
        let PregateReadings { ours, default_route_device, foreign_tun_device, dns } = readings;

        match pregate::decide(&ours, &default_route_device, &foreign_tun_device, &dns) {
            pregate::Verdict::Clear => {
                status.takeover.step("pregate: clear");
                self.takeover_line(
                    logs,
                    "step",
                    &[("step", "pregate"), ("result", "clear"), ("source", source)],
                );
                None
            }
            pregate::Verdict::Refuse(refusal) => {
                let text = refusal.explain();
                let stamp = local_stamp();
                status.takeover.set_state(TakeoverState::Standby, &stamp);
                status.takeover.reason = text.clone();
                status.takeover.steps.clear();
                status.takeover.step(format!("pregate: {}", refusal.reason()));
                self.takeover_line(
                    logs,
                    "enter",
                    &[
                        ("source", source),
                        ("result", "blocked"),
                        ("code", refusal.reason()),
                        ("device", refusal.device()),
                        ("reason", &text),
                    ],
                );
                Some(text)
            }
        }
    }

    fn takeover_kill_gate(&self, status: &StatusSnapshot) -> Option<String> {
        let kill = &status.audit.kill;
        if kill.state.is_empty() {
            return None;
        }
        // v6.1.2: this string is shown verbatim in the yellow pill on the overview card, so it is written for
        // the person reading it, never for the log: no device-instance path (`SWD\WINTUN\{...}`), no evidence
        // codes. A named device is enough to recognise it; the paths stay in status.json for support.
        match kill.state.as_str() {
            "offered" => {
                let who = if kill.device_name.trim().is_empty() { "另一个 TUN" } else { kill.device_name.trim() };
                Some(format!(
                    "强杀申请待点头：「{who}」还占着默认路由，点「确认强杀」后才会接管它"
                ))
            }
            "skipped" if matches!(
                kill.skip_reason.as_str(),
                "cooling" | "capped" | "silenced" | "upstream-down" | "patching"
            ) =>
            {
                let why = match kill.skip_reason.as_str() {
                    "cooling" => "刚处理过它，还在冷却期",
                    "capped" => "本轮自动处理的次数已到上限",
                    "silenced" => "你之前选了不再动它",
                    "upstream-down" => "上游还没就绪",
                    _ => "正在打补丁",
                };
                Some(format!("强杀门控未放行：{why}"))
            }
            _ => None,
        }
    }

    /// Consume one `takeover` or `release` intent, or restore one after restart (`K5`).
    #[allow(clippy::too_many_arguments)]
    fn handle_takeover(
        &self,
        paths: &AppPaths,
        settings: &LocalEgressConfig,
        active_core: CoreKind,
        status: &mut StatusSnapshot,
        logs: &Logs,
        audit: &mut AuditRuntime,
        core: &mut Option<CoreProcess>,
        stop: &AtomicBool,
        tun_baseline: &mut Option<TunnelId>,
        tun_healed: &mut bool,
        ledger: &mut Ledger,
        live_sampler: &mut LiveSampler,
        request: &TakeoverIntent,
    ) {
        let word = request.word();
        if word.is_empty() {
            return;
        }
        let stamp = local_stamp();
        let started = Instant::now();
        let by = if request.requested_by.is_empty() { "gui" } else { &request.requested_by };
        takeover_io::save_intent(paths, word, by, &stamp);
        status.takeover.intent = word.to_string();
        status.takeover.requested_by = by.to_string();

        if word == "release" {
            self.release_takeover(paths, settings, status, logs, audit, core, active_core, by, started);
            return;
        }

        if status.takeover.taken_over() && status.health {
            status.takeover.step("already-taken-over");
            self.takeover_line(logs, "step", &[("step", "already-taken-over"), ("result", "noop")]);
            self.publish(paths, status, logs);
            return;
        }

        if let Some(block) = self.takeover_kill_gate(status) {
            status.takeover.set_state(TakeoverState::Standby, &stamp);
            status.takeover.reason = block.clone();
            status.takeover.step(format!("kill-gate: {block}"));
            self.takeover_line(
                logs,
                "enter",
                &[("source", by), ("result", "blocked"), ("reason", &block)],
            );
            self.publish(paths, status, logs);
            return;
        }

        // v6.1.1: the same network pre-gate the boot path runs. A click does not override it either — taking
        // over into a rival's fake-ip pool is the deadlock whether it was asked for or not, and the way out is
        // written in the reason: delete the other tunnel, then take over.
        if let Some(block) = self.net_pregate(active_core, settings, status, logs, by) {
            status.takeover.set_state(TakeoverState::Standby, &stamp);
            status.takeover.reason = block;
            self.publish(paths, status, logs);
            return;
        }

        let from = status.takeover.state().unwrap_or(TakeoverState::Standby);
        let Some(next) = takeover_io::transition(from, TakeoverEvent::Enter) else {
            logs.guard(&format!("takeover refused: illegal transition from {}", from.as_str()));
            return;
        };
        status.takeover.set_state(next, &stamp);
        status.takeover.reason.clear();
        status.takeover.steps.clear();
        status.takeover.verify.clear();
        status.takeover.verify_at.clear();
        status.takeover.elapsed_ms = 0;
        self.takeover_line(logs, "enter", &[("source", by), ("from", from.as_str())]);
        self.takeover_line(logs, "step", &[("step", "kill-gate"), ("result", "clear")]);
        status.takeover.step("kill-gate: clear");
        // v5.1: while the tunnel is up, Windows must stop asking the physical NIC's resolvers in parallel with
        // the TUN's. The prior state is persisted first and the restore is symmetric (release, rollback, stop,
        // and the boot sweep below). A failure is a log line, never a blocked takeover.
        self.suppress_parallel_dns(paths, logs, by);
        // 6.1.0: and apps must stop finding a public IPv6 path of their own while the tunnel carries v4 only.
        // Installed before the core spawns, so the verify step already runs on a machine that cannot leak v6.
        self.guard_public_ipv6(settings, status, logs, by);
        // 6.1.4: close the DNS bypass through on-link private/link-local resolvers before the core spawns.
        self.guard_dns_bypass(status, logs, by);
        self.publish(paths, status, logs);

        let budget = Instant::now() + Duration::from_millis(TAKEOVER_TIMEOUT_MS);
        let heal = self.heal_before_start(paths, settings, logs, "takeover-enter", active_core);
        *tun_baseline = heal.baseline;
        *tun_healed = heal.healed;
        if let Some(reason) = heal.blocked {
            status.takeover.step("heal: blocked");
            self.takeover_line(logs, "step", &[("step", "heal"), ("result", "blocked"), ("reason", &reason)]);
            self.takeover_rollback(paths, status, logs, core, &reason, by, started, false);
            return;
        }
        status.takeover.step("heal: ok");
        self.takeover_line(logs, "step", &[("step", "heal"), ("result", "ok")]);
        self.publish(paths, status, logs);

        if Instant::now() >= budget {
            self.takeover_rollback(paths, status, logs, core, "timeout-30s", by, started, true);
            return;
        }
        if let Some(mut old) = core.take() {
            old.terminate();
        }
        ledger.tun(TunPhase::Starting, "takeover-core-spawn", &logs.watcher);
        // P0-1 (v5.0.1): the spawned core must be **kept** in `core`. A local `spawned` was dropped when
        // this function returned, and `Drop for CoreProcess` terminates the job (KILL_ON_JOB_CLOSE), so the
        // engine died within a second of `verify ok` while the loop's dead-core watchdog saw `core == None`
        // and stayed silent — "taken-over, no reading, no rollback" with nothing in the logs.
        *core = self.start_core(paths, status, logs, ledger, active_core);
        if core.is_none() {
            status.takeover.step("spawn: failed");
            self.takeover_line(logs, "step", &[("step", "spawn"), ("result", "failed")]);
            self.takeover_rollback(paths, status, logs, core, "no-core", by, started, false);
            return;
        }
        status.takeover.step("spawn: ok");
        self.takeover_line(logs, "step", &[("step", "spawn"), ("result", "ok")]);
        self.publish(paths, status, logs);

        let core_log_mark = core_proc::log_size(paths.root());
        let ready = self.wait_for_controller_bounded(paths, stop, status, logs, core.as_ref(), Some(budget))
            && self.verify_core_ready(
                stop,
                core,
                ReadyCheck {
                    paths,
                    core: active_core,
                    settings,
                    status,
                    logs,
                    log_offset: core_log_mark,
                    tun_baseline: tun_baseline.clone(),
                    tun_healed: *tun_healed,
                    budget: Some(budget),
                },
            );
        if !ready {
            let reason = if Instant::now() >= budget {
                "timeout-30s".to_string()
            } else if status.last_error.is_empty() {
                "verify-failed".to_string()
            } else {
                status.last_error.clone()
            };
            let hit = reason == "timeout-30s";
            self.takeover_rollback(paths, status, logs, core, &reason, by, started, hit);
            return;
        }

        ledger.tun(TunPhase::Healthy, "takeover-verify-ok", &logs.watcher);
        status.controller = true;
        status.health = true;
        status.service = "running".to_string();
        status.recovery_blocked = false;
        status.recovery_blocked_reason.clear();
        let done = local_stamp();
        status.takeover.set_state(TakeoverState::TakenOver, &done);
        status.takeover.verify = "ok".to_string();
        status.takeover.verify_at = done.clone();
        status.takeover.elapsed_ms = started.elapsed().as_millis() as u64;
        status.takeover.reason.clear();
        status.takeover.step(format!("verify: ok · {done}"));
        self.takeover_line(logs, "step", &[("step", "verify"), ("result", "ok"), ("at", &done)]);
        self.takeover_line(
            logs,
            "result",
            &[("result", "ok"), ("verify", "ok"), ("elapsed_ms", &status.takeover.elapsed_ms.to_string())],
        );
        audit.request_recheck("takeover-enter", &logs.watcher);
        // M: one real beat right here, published together with the taken-over state — the first window that
        // reads `taken-over` then already has a reading and a whole evidence chain, instead of "no reading"
        // and a degraded capsule until the next 1 s beat lands.
        live_sampler.sample(paths, settings, status, stop, active_core);
        self.publish(paths, status, logs);
        logs.guard("takeover finished: controller answered and the TUN adapter is up; a re-check was asked for");
    }

    /// K2 release: stop the core, clear a leftover adapter of ours, then ask for a fresh audit (U4 default on).
    fn release_takeover(
        &self,
        paths: &AppPaths,
        settings: &LocalEgressConfig,
        status: &mut StatusSnapshot,
        logs: &Logs,
        audit: &mut AuditRuntime,
        core: &mut Option<CoreProcess>,
        active_core: CoreKind,
        by: &str,
        started: Instant,
    ) {
        let stamp = local_stamp();
        let from = status.takeover.state().unwrap_or(TakeoverState::Standby);
        let Some(next) = takeover_io::transition(from, TakeoverEvent::Release) else {
            status.takeover.set_state(TakeoverState::Standby, &stamp);
            self.publish(paths, status, logs);
            return;
        };
        status.takeover.set_state(next, &stamp);
        status.takeover.steps.clear();
        status.takeover.reason.clear();
        self.takeover_line(logs, "release", &[("source", by), ("from", from.as_str())]);
        self.publish(paths, status, logs);

        if let Some(mut running) = core.take() {
            let pid = running.pid();
            running.terminate();
            logs.guard(&format!("takeover release: core {pid} terminated"));
            status.takeover.step(format!("stop: core {pid}"));
        } else {
            status.takeover.step("stop: no-core");
        }
        self.takeover_line(logs, "step", &[("step", "stop"), ("result", "ok")]);
        status.mihomo_pid = 0;
        status.controller = false;
        status.health = false;
        status.service = "running".to_string();
        status.recovery_blocked = false;
        status.recovery_blocked_reason.clear();
        self.publish(paths, status, logs);

        let cleared = tun_heal::remove_stale_adapter_detailed(&expected_tun_adapter_name_for(settings, active_core));
        let clear_word = match cleared.0 {
            tun_heal::HealOutcome::Removed => "removed",
            tun_heal::HealOutcome::NotOurs => "none",
            tun_heal::HealOutcome::Failed(_) => "failed",
        };
        status.takeover.step(format!("clear: {clear_word}"));
        self.takeover_line(logs, "step", &[("step", "clear"), ("result", clear_word)]);
        // v5.1 P0: the tunnel is gone but the resolver cache still holds the fake-ip answers it produced.
        // Bounded and non-fatal; the step line is evidence that a release really covered the cache.
        flush_dns_cache(logs);
        status.takeover.step("dns: flushed");
        let done = local_stamp();
        status.takeover.set_state(TakeoverState::Standby, &done);
        status.takeover.intent = "release".to_string();
        status.takeover.elapsed_ms = started.elapsed().as_millis() as u64;
        status.takeover.reason.clear();
        status.takeover.step("recheck: asked");
        // v5.1: the resolver policy goes back exactly as it was, before anything else is announced as done.
        self.restore_parallel_dns(paths, logs);
        // 6.1.0: and the public-IPv6 block goes with it — a released machine must be the machine the user had.
        self.restore_public_ipv6(status, logs);
        // 6.1.4: and the DNS bypass block leaves with the tunnel; released machines get their LAN resolvers back.
        self.restore_dns_bypass(status, logs);
        audit.request_recheck("takeover-release", &logs.watcher);
        self.takeover_line(
            logs,
            "result",
            &[("result", "ok"), ("verify", "released"), ("elapsed_ms", &status.takeover.elapsed_ms.to_string())],
        );
        self.publish(paths, status, logs);
    }

    /// K2 failure / 30 s timeout: stop whatever was spawned, go back to standby, and never pretend success.
    fn takeover_rollback(
        &self,
        paths: &AppPaths,
        status: &mut StatusSnapshot,
        logs: &Logs,
        core: &mut Option<CoreProcess>,
        reason: &str,
        by: &str,
        started: Instant,
        timeout: bool,
    ) {
        if let Some(mut running) = core.take() {
            running.terminate();
        }
        status.mihomo_pid = 0;
        status.controller = false;
        status.health = false;
        let stamp = local_stamp();
        status.takeover.set_state(TakeoverState::Standby, &stamp);
        status.takeover.intent = "release".to_string();
        status.takeover.reason = reason.to_string();
        status.takeover.verify = if timeout { "timeout-30s".to_string() } else { reason.to_string() };
        status.takeover.verify_at = stamp.clone();
        status.takeover.elapsed_ms = started.elapsed().as_millis() as u64;
        status.takeover.step(format!("rollback: {reason}"));
        // A rollback lands on standby like a release does, so the resolver policy goes back with it.
        self.restore_parallel_dns(paths, logs);
        // 6.1.0: so does the public-IPv6 block — a rollback must not leave a machine with no tunnel and no v6.
        self.restore_public_ipv6(status, logs);
        // 6.1.4: a rollback must not leave the DNS bypass rule behind either.
        self.restore_dns_bypass(status, logs);
        takeover_io::save_intent(paths, "release", by, &stamp);
        self.takeover_line(logs, "step", &[("step", "rollback"), ("reason", reason)]);
        self.takeover_line(
            logs,
            "result",
            &[
                ("result", if timeout { "rolled-back" } else { "failed" }),
                ("verify", &status.takeover.verify),
                ("elapsed_ms", &status.takeover.elapsed_ms.to_string()),
            ],
        );
        self.publish(paths, status, logs);
    }

    /// Execute a consented patch (J4) and record the outcome. Never reached without a request file: the
    /// window writes one only from an explicit button, so nothing here runs on its own (J6/U6).
    #[allow(clippy::too_many_arguments)]
    fn handle_patch(
        &self,
        paths: &AppPaths,
        settings: &LocalEgressConfig,
        active_core: CoreKind,
        status: &mut StatusSnapshot,
        logs: &Logs,
        audit: &mut AuditRuntime,
        core: &mut Option<CoreProcess>,
        stop: &AtomicBool,
        tun_baseline: &mut Option<TunnelId>,
        tun_healed: &mut bool,
        ledger: &mut Ledger,
        request: &audit_runner::RequestFile,
    ) {
        let item = if request.item.trim().is_empty() { "j4.1" } else { request.item.trim() };
        let by = if request.requested_by.trim().is_empty() { "unknown" } else { request.requested_by.trim() };
        logs.guard(&format!(
            "patch requested: item {item} by {by} at {} (consent recorded)",
            if request.requested_at.trim().is_empty() { "unknown" } else { &request.requested_at }
        ));

        let publish_with = |status: &StatusSnapshot, audit: &AuditRuntime, logs: &Logs| {
            let mut snap = status.clone();
            audit.mirror(&mut snap);
            self.publish(paths, &mut snap, logs);
        };

        match item {
            "j4.1" => {
                // The gate (2.3.1 field, 07:43): on a v4-only tunnel the takeover starts, verifies, re-checks
                // the same `p2 leak` and rolls back — after deleting and recreating the shared `Meta` adapter
                // that the user's other VPN then rebuilds. A known-inert patch is refused, not run.
                if status.audit.j4_1_blocked_by_v6(settings.ip.ipv6) {
                    audit.patch_refused(
                        "j4.1",
                        "v6-not-carried: the tunnel does not carry IPv6 (ip.ipv6=false), so this takeover would re-check the same P2 leak and roll back; j4.7 is the item that would carry it",
                        &logs.watcher,
                    );
                    publish_with(status, audit, logs);
                    logs.guard(
                        "patch j4.1 refused: the tunnel does not carry IPv6, so the takeover cannot clear P2",
                    );
                    return;
                }
                // The declared mechanism (U10): the consented takeover starts the core exactly like a normal
                // start — same heal, same verifier — and the re-check decides whether the leak is gone.
                audit.patch_enter("j4.1", by, &logs.watcher);
                publish_with(status, audit, logs);
                logs.watcher
                    .write_line(&format!(
                        "patch-before item=j4.1 core={} health={} adapter={}",
                        if core.is_some() { "running" } else { "none" },
                        status.health,
                        status.adapter
                    ))
                    .ok();
                let started = self.apply_tun_patch(
                    paths,
                    settings,
                    active_core,
                    status,
                    logs,
                    core,
                    stop,
                    tun_baseline,
                    tun_healed,
                    ledger,
                    "patch-j4.1",
                );
                let audit_base = status.clone();
                let audit_publish = |state: &le_core::audit::AuditStatus| {
                    let mut snap = audit_base.clone();
                    snap.audit = state.clone();
                    self.publish(paths, &mut snap, &logs);
                };
                let recovered = started
                    && audit.recheck_after_patch(
                        settings,
                        &logs.watcher,
                        le_core::audit::ProbeId::P2,
                        &audit_publish,
                    );
                let note = if !started {
                    "the core did not come up, so nothing was changed"
                } else if recovered {
                    "P2 no longer sees the local IPv6 prefix after the takeover"
                } else {
                    "the takeover did not clear P2"
                };
                if started && !recovered {
                    // J4's rollback rule: a patch that did not help must leave the machine as it was.
                    if let Some(mut old) = core.take() {
                        let pid = old.pid();
                        old.terminate();
                        logs.guard(&format!("patch j4.1 rolled back: core {pid} terminated"));
                    }
                    status.controller = false;
                    status.health = false;
                    status.service = "running".to_string();
                    status.mihomo_pid = 0;
                    logs.watcher
                        .write_line("patch-rollback item=j4.1 core=terminated adapter=released routes=untouched")
                        .ok();
                }
                audit.patch_finish(
                    "j4.1",
                    if recovered { "ok" } else { "rolled-back" },
                    note,
                    &logs.watcher,
                    recovered,
                );
                publish_with(status, audit, logs);
            }
            "j4.3" => {
                // The residue itself is cleared by the window (it runs in the user's session and can notify
                // WinINET); the service records the consent and verifies with its own re-check.
                audit.patch_enter("j4.3", by, &logs.watcher);
                publish_with(status, audit, logs);
                let audit_base = status.clone();
                let audit_publish = |state: &le_core::audit::AuditStatus| {
                    let mut snap = audit_base.clone();
                    snap.audit = state.clone();
                    self.publish(paths, &mut snap, &logs);
                };
                let recovered = audit.recheck_after_patch(
                    settings,
                    &logs.watcher,
                    le_core::audit::ProbeId::P6,
                    &audit_publish,
                );
                audit.patch_finish(
                    "j4.3",
                    if recovered { "ok" } else { "failed" },
                    if recovered {
                        "the dead loopback proxy is gone"
                    } else {
                        "P6 still sees a system proxy that does not answer"
                    },
                    &logs.watcher,
                    recovered,
                );
                publish_with(status, audit, logs);
            }
            other => {
                audit.patch_enter(other, by, &logs.watcher);
                audit.patch_refuse(
                    other,
                    "this mechanism is a proposal and is not in this build (U10)",
                    &logs.watcher,
                );
                publish_with(status, audit, logs);
            }
        }
    }

    /// j4.1's takeover, with the same cleanup and verifier a normal start uses. Returns true only when the
    /// controller answered **and** the tunnel was verified up. `trigger` names the caller in the heal line —
    /// `patch-j4.1` or `kill-j4.8` — so the log can tell which consent started this spawn. `active_core` is the
    /// core the service is actually running, not the boot-time settings copy, so a takeover after a live switch
    /// spawns and verifies the right one.
    #[allow(clippy::too_many_arguments)]
    fn apply_tun_patch(
        &self,
        paths: &AppPaths,
        settings: &LocalEgressConfig,
        active_core: CoreKind,
        status: &mut StatusSnapshot,
        logs: &Logs,
        core: &mut Option<CoreProcess>,
        stop: &AtomicBool,
        tun_baseline: &mut Option<TunnelId>,
        tun_healed: &mut bool,
        ledger: &mut Ledger,
        trigger: &str,
    ) -> bool {
        let mut live_settings = settings.clone();
        live_settings.core = active_core;
        let settings = &live_settings;
        let heal = self.heal_before_start(paths, settings, logs, trigger, active_core);
        *tun_baseline = heal.baseline;
        *tun_healed = heal.healed;
        if let Some(reason) = heal.blocked {
            ledger.tun(TunPhase::StartRefused, "heal-blocked-patch", &logs.watcher);
            self.record_tun_failure(paths, status, logs, reason);
            return false;
        }
        ledger.tun(TunPhase::Starting, "patch-core-spawn", &logs.watcher);
        *core = self.start_core(paths, status, logs, ledger, settings.core);
        let log_mark = core_proc::log_size(paths.root());
        if core.is_none() {
            ledger.tun(TunPhase::NotServing, "core-did-not-start", &logs.watcher);
            return false;
        }
        if !self.wait_for_controller(paths, stop, status, logs, core.as_ref()) {
            ledger.tun(TunPhase::NotServing, "controller-silent", &logs.watcher);
            return false;
        }
        let ready = self.verify_core_ready(
            stop,
            core,
            ReadyCheck {
                paths,
                core: active_core,
                settings,
                status,
                logs,
                log_offset: log_mark,
                tun_baseline: tun_baseline.clone(),
                tun_healed: *tun_healed,
                budget: None,
            },
        );
        if !ready {
            ledger.tun(TunPhase::NotServing, "verify-failed", &logs.watcher);
            return false;
        }
        ledger.tun(TunPhase::Healthy, "verify-ok", &logs.watcher);
        status.controller = true;
        status.health = true;
        status.service = "running".to_string();
        status.recovery_blocked = false;
        status.recovery_blocked_reason.clear();
        logs.guard("patch j4.1: the core answered and the TUN adapter is up");
        true
    }

    /// Service-layer core switch with automatic rollback (N1).
    ///
    /// Evidence lines use the same `evidence::line` shape as the rest of the watcher log:
    /// `core-switch phase=enter from=… to=… reason=…`, then `phase=result result=ok|rolled-back|failed
    /// reason=…`. The old core is stopped, the residual adapter healed through the existing chain, the
    /// new config rendered/translated, the new core started and verified; any failure restores the
    /// previous config and core.
    #[allow(clippy::too_many_arguments)]
    fn handle_core_switch(
        &self,
        paths: &AppPaths,
        settings: &LocalEgressConfig,
        active_core: &mut CoreKind,
        status: &mut StatusSnapshot,
        logs: &Logs,
        core: &mut Option<CoreProcess>,
        stop: &AtomicBool,
        tun_baseline: &mut Option<TunnelId>,
        tun_healed: &mut bool,
        ledger: &mut Ledger,
        request: &CoreSwitchRequest,
    ) {
        let from = *active_core;
        let to = request.target;
        let by = if request.requested_by.trim().is_empty() { "unknown" } else { request.requested_by.trim() };
        let line = |phase: &str, result: &str, reason: &str| {
            logs.watcher.write_line(&evidence::line(
                "core-switch",
                &[
                    ("phase", phase),
                    ("from", from.as_str()),
                    ("to", to.as_str()),
                    ("result", result),
                    ("reason", reason),
                    ("by", by),
                ],
            )).ok();
        };
        line("enter", "pending", "core-switch-request");
        logs.guard(&format!(
            "core switch requested: {} → {} by {} at {}",
            from.as_str(),
            to.as_str(),
            by,
            if request.requested_at.trim().is_empty() { "unknown" } else { &request.requested_at }
        ));

        if from == to {
            line("result", "ok", "already-active");
            return;
        }
        let backup = read_text(&paths.config_file());
        let mut next_settings = settings.clone();
        next_settings.core = to;
        let config_text = match serde_json::to_string_pretty(&next_settings) {
            Ok(text) => text,
            Err(err) => {
                line("result", "failed", &format!("config-serialize: {err}"));
                status.last_error = err.to_string();
                return;
            }
        };
        if let Err(err) = atomic_write(&paths.config_file(), config_text.as_bytes()) {
            line("result", "failed", &format!("config-write: {err}"));
            status.last_error = err.to_string();
            return;
        }

        // Stop the old core through its job object, then clear any residual adapter with the
        // same heal chain a normal start uses.
        if let Some(mut old) = core.take() {
            let pid = old.pid();
            old.terminate();
            logs.guard(&format!("core {pid} ({}) stopped for core switch", from.as_str()));
        }
        status.mihomo_pid = 0;
        status.controller = false;
        status.health = false;
        self.publish(paths, status, logs);

        let heal = self.heal_before_start(paths, &next_settings, logs, "core-switch", to);
        *tun_baseline = heal.baseline;
        *tun_healed = heal.healed;
        if let Some(reason) = heal.blocked {
            line("result", "failed", &format!("heal-blocked: {reason}"));
            self.record_tun_failure(paths, status, logs, reason);
            self.rollback_core_switch(
                paths, settings, from, backup, status, logs, core, stop, tun_baseline, tun_healed,
                ledger, "heal-blocked",
            );
            return;
        }
        self.render_configs(paths, &next_settings, to, status, logs);
        ledger.tun(TunPhase::Starting, "core-switch-spawn", &logs.watcher);
        *core = self.start_core(paths, status, logs, ledger, to);
        let log_mark = core_proc::log_size(paths.root());
        let ready = core.is_some()
            && self.wait_for_controller(paths, stop, status, logs, core.as_ref())
            && self.verify_core_ready(
                stop,
                core,
                ReadyCheck {
                    paths,
                    core: to,
                    settings: &next_settings,
                    status,
                    logs,
                    log_offset: log_mark,
                    tun_baseline: tun_baseline.clone(),
                    tun_healed: *tun_healed,
                    budget: None,
                },
            );
        if ready {
            *active_core = to;
            status.core_kind = to.as_str().to_string();
            status.controller = true;
            status.health = true;
            status.service = "running".to_string();
            status.recovery_blocked = false;
            status.recovery_blocked_reason.clear();
            ledger.tun(TunPhase::Healthy, "core-switch-verify-ok", &logs.watcher);
            line("result", "ok", "controller-and-tun-verified");
            logs.guard(&format!("core switch finished: {} is active", to.as_str()));
            return;
        }
        let reason = status.recovery_blocked_reason.clone();
        let reason = if reason.is_empty() { "verify-failed".to_string() } else { reason };
        line("result", "rolled-back", &reason);
        ledger.tun(TunPhase::NotServing, "core-switch-verify-failed", &logs.watcher);
        self.rollback_core_switch(
            paths, settings, from, backup, status, logs, core, stop, tun_baseline, tun_healed,
            ledger, &reason,
        );
    }

    /// Restore the previous core after a failed switch, and verify it came back healthy.
    #[allow(clippy::too_many_arguments)]
    fn rollback_core_switch(
        &self,
        paths: &AppPaths,
        settings: &LocalEgressConfig,
        previous: CoreKind,
        backup: Option<String>,
        status: &mut StatusSnapshot,
        logs: &Logs,
        core: &mut Option<CoreProcess>,
        stop: &AtomicBool,
        tun_baseline: &mut Option<TunnelId>,
        tun_healed: &mut bool,
        ledger: &mut Ledger,
        reason: &str,
    ) {
        let mut restored = settings.clone();
        if let Some(old) = backup {
            let _ = atomic_write(&paths.config_file(), old.as_bytes());
            if let Ok(parsed) = LocalEgressConfig::from_json(&old) {
                restored = parsed;
            }
        }
        restored.core = previous;
        if let Some(mut failed) = core.take() {
            let pid = failed.pid();
            failed.terminate();
            logs.guard(&format!("failed core {pid} terminated during rollback"));
        }
        let heal = self.heal_before_start(paths, &restored, logs, "core-switch-rollback", previous);
        *tun_baseline = heal.baseline;
        *tun_healed = heal.healed;
        if let Some(blocked) = heal.blocked {
            logs.watcher
                .write_line(&evidence::line(
                    "core-switch",
                    &[("phase", "rollback"), ("result", "failed"), ("reason", &blocked)],
                ))
                .ok();
            self.record_tun_failure(paths, status, logs, blocked);
            return;
        }
        self.render_configs(paths, &restored, previous, status, logs);
        *core = self.start_core(paths, status, logs, ledger, previous);
        let log_mark = core_proc::log_size(paths.root());
        let back = core.is_some()
            && self.wait_for_controller(paths, stop, status, logs, core.as_ref())
            && self.verify_core_ready(
                stop,
                core,
                ReadyCheck {
                    paths,
                    core: previous,
                    settings: &restored,
                    status,
                    logs,
                    log_offset: log_mark,
                    tun_baseline: tun_baseline.clone(),
                    tun_healed: *tun_healed,
                    budget: None,
                },
            );
        status.core_kind = previous.as_str().to_string();
        if back {
            status.controller = true;
            status.health = true;
            status.service = "running".to_string();
            status.recovery_blocked = false;
            status.recovery_blocked_reason.clear();
            status.last_error.clear();
            ledger.tun(TunPhase::Healthy, "core-switch-rollback-ok", &logs.watcher);
            logs.watcher
                .write_line(&evidence::line(
                    "core-switch",
                    &[
                        ("phase", "rollback"),
                        ("result", "ok"),
                        ("restored", previous.as_str()),
                        ("reason", reason),
                    ],
                ))
                .ok();
            logs.guard(&format!("core switch rolled back to {} ({reason})", previous.as_str()));
        } else {
            status.last_error = format!("core-switch rollback to {} failed: {reason}", previous.as_str());
            logs.watcher
                .write_line(&evidence::line(
                    "core-switch",
                    &[
                        ("phase", "rollback"),
                        ("result", "failed"),
                        ("restored", previous.as_str()),
                        ("reason", reason),
                    ],
                ))
                .ok();
            logs.guard(&status.last_error);
        }
    }

    /// Render the config for `kind` from the live config and the live adapter table.
    ///
    /// `mihomo` writes `bin\mihomo\config.generated.yaml` exactly as 2.3.1 did. `clash-rs` runs the
    /// same render through [`le_core::clashrs::translate`] and writes `bin\clash-rs\config.generated.yaml`;
    /// every unsupported field or translation is logged as a warning, never silently discarded.
    fn render_configs(
        &self,
        paths: &AppPaths,
        settings: &LocalEgressConfig,
        kind: CoreKind,
        status: &mut StatusSnapshot,
        logs: &Logs,
    ) {
        match render::render_for(paths, settings) {
            Ok(setup) => {
                for warning in &setup.rendered.warnings {
                    logs.guard(&format!("render warning: {warning}"));
                }
                for dropped in &setup.rendered.dropped {
                    logs.guard(&format!("render dropped {dropped}"));
                }
                let outcome: Result<(PathBuf, usize), String> = if kind == CoreKind::Mihomo {
                    setup.commit().map(|()| (setup.target.clone(), setup.rendered.path_lines())).map_err(|err| err.to_string())
                } else {
                    let translated = clashrs::translate(&setup.rendered.yaml);
                    for warning in &translated.warnings {
                        logs.guard(&format!("clash-rs translate warning: {warning}"));
                        logs.watcher(&format!("clash-rs-translate warning={warning}"));
                    }
                    let target = paths.generated_config_for(kind);
                    let result = write_translated_config(&target, &translated.yaml);
                    result.map(|()| (target, translated.yaml.lines().count()))
                };
                match outcome {
                    Ok((target, lines)) => logs.guard(&format!(
                        "rendered {} ({} lines, interface {}, controller {})",
                        target.display(),
                        lines,
                        setup.rendered.pinned.as_deref().unwrap_or("auto-detect"),
                        setup
                            .controller
                            .as_ref()
                            .map_or("off".to_string(), |binding| format!("127.0.0.1:{}", binding.port))
                    )),
                    Err(err) => {
                        logs.guard(&format!("rendering failed: {err}"));
                        status.last_error = err.to_string();
                    }
                }
            }
            Err(err) => {
                logs.guard(&format!("rendering failed: {err}; the existing config is used unchanged"));
                status.last_error = err.to_string();
            }
        }
    }

    // -- upstream auto-follow -------------------------------------------------

    /// Per-candidate handshake bound. A local proxy answers in single-digit milliseconds; this mirrors the
    /// GUI sweep's short bound so a dead port does not stall the heartbeat.
    const FOLLOW_HANDSHAKE_TIMEOUT: Duration = Duration::from_millis(400);
    const FOLLOW_CANDIDATES_MAX: usize = 12;

    /// PID 4 is the System process hosting HTTP.sys; its registered local endpoints (NV containers,
    /// RPC-style HTTP servers) are never proxy upstreams, so they are skipped before any handshake.
    const SYSTEM_HTTP_PID: u32 = 4;

    fn is_system_endpoint(item: &TcpListenerInfo) -> bool {
        item.pid == Self::SYSTEM_HTTP_PID
    }

    /// One heartbeat of follow observation. Runs only while the core is live, healthy and not in recovery
    /// or hotspot mode; the strict AND rule and debounce live in [`FollowGuard`].
    fn tick_follow(
        &self,
        paths: &AppPaths,
        follow: &mut FollowGuard,
        status: &mut StatusSnapshot,
        logs: &Logs,
    ) {
        let cfg = read_settings(paths);
        if !cfg.auto_follow_enabled() {
            return;
        }
        if !status.controller || !status.health || status.service != "running" {
            return;
        }
        if status.recovery_blocked || status.hotspot_compat {
            return;
        }

        let old_alive = handshake_kind(
            cfg.upstream.kind,
            &cfg.upstream.host,
            cfg.upstream.port,
            Self::FOLLOW_HANDSHAKE_TIMEOUT,
        )
        .is_ok();

        let candidates = self.scan_follow_candidates(&cfg);
        match follow.observe(Instant::now(), old_alive, &candidates) {
            FollowDecision::Hold => {
                // A "both alive" hint is transient; once the other port disappears it must not linger.
                // The followed / follow-failed results stay visible until the next event overrides them.
                if !follow.is_in_flight() && status.follow_state == "prompt" {
                    status.follow_state = String::new();
                    status.follow_target = String::new();
                    status.follow_message = String::new();
                }
            }
            FollowDecision::PromptOnly => {
                // Old and new both answer: surface a hint only, never switch.
                status.follow_state = "prompt".to_string();
                if let Some(candidate) = candidates.first() {
                    status.follow_target = candidate.label();
                    status.follow_message = format!("another proxy answers on {}", candidate.label());
                }
            }
            FollowDecision::Ready(candidate) => {
                self.apply_follow(paths, &cfg, follow, &candidate, status, logs);
            }
        }
    }

    /// Local listeners that answered a real handshake, excluding the current upstream and the ports this
    /// project owns (controller, hotspot proxy). An open port that speaks neither SOCKS5 nor HTTP is not
    /// a proxy and is dropped by [`probe_kind`].
    fn scan_follow_candidates(&self, cfg: &LocalEgressConfig) -> Vec<FollowCandidate> {
        let Ok(listeners) = list_tcp_listeners() else { return Vec::new() };
        let excluded = [cfg.upstream.port, cfg.controller.port, 8899u16];
        let mut seen = std::collections::HashSet::new();
        let mut out: Vec<FollowCandidate> = Vec::new();
        for item in listeners {
            if excluded.contains(&item.port) {
                continue;
            }
            if Self::is_system_endpoint(&item) {
                continue;
            }
            let loopback = matches!(item.address.as_str(), "127.0.0.1" | "::1" | "0.0.0.0" | "::");
            if !loopback || !seen.insert(item.port) {
                continue;
            }
            let host = match item.address.as_str() {
                "0.0.0.0" | "::" | "" => "127.0.0.1",
                other => other,
            };
            if let Some(answer) = probe_kind(host, item.port, Self::FOLLOW_HANDSHAKE_TIMEOUT) {
                out.push(FollowCandidate {
                    kind: answer.kind,
                    host: host.to_string(),
                    port: item.port,
                    millis: answer.millis,
                });
            }
            if out.len() >= Self::FOLLOW_CANDIDATES_MAX {
                break;
            }
        }
        out.sort_by_key(|item| item.millis);
        out
    }

    /// Migrate to `candidate` through the same verified hot-reload pipeline a manual switch uses: validate
    /// → atomic write → render + commit ACL → `PUT /configs?force=true` → GET read-back → `GET /proxies`
    /// node check → drop old connections. Any failure rolls the old config back and lands in an explicit
    /// failed state; it never silently keeps a half-applied upstream.
    fn apply_follow(
        &self,
        paths: &AppPaths,
        _current: &LocalEgressConfig,
        follow: &mut FollowGuard,
        candidate: &FollowCandidate,
        status: &mut StatusSnapshot,
        logs: &Logs,
    ) {
        follow.set_in_flight(true);
        status.follow_state = "following".to_string();
        status.follow_target = candidate.label();
        status.follow_message = String::new();
        self.publish(paths, status, logs);

        let backup = read_text(&paths.config_file());

        let result = self.follow_pipeline(paths, candidate, logs);
        match result {
            Ok(()) => {
                let _ = record_upstream_history(
                    paths,
                    candidate.kind.as_str(),
                    &candidate.host,
                    candidate.port,
                    "",
                );
                status.follow_state = "followed".to_string();
                status.follow_message = format!("followed {}", candidate.label());
                follow.set_in_flight(false);
                logs.guard(&format!("upstream followed: {}", candidate.label()));
            }
            Err(reason) => {
                self.rollback_follow(paths, backup, follow, candidate, status, logs, reason);
            }
        }
    }

    /// The verified pipeline itself. Returns the first step that did not hold up; the caller owns the
    /// rollback and the status write.
    fn follow_pipeline(
        &self,
        paths: &AppPaths,
        candidate: &FollowCandidate,
        logs: &Logs,
    ) -> Result<(), String> {
        let old_text = read_text(&paths.config_file()).ok_or("config file is unreadable")?;
        let mut next = LocalEgressConfig::from_json(&old_text)
            .map_err(|err| format!("config is invalid: {err}"))?;
        next.upstream.kind = candidate.kind;
        next.upstream.host = candidate.host.clone();
        next.upstream.port = candidate.port;
        next.validate().map_err(|err| format!("config validation failed: {err}"))?;

        let text = serde_json::to_string_pretty(&next)
            .map_err(|err| format!("config could not be serialized: {err}"))?;
        atomic_write(&paths.config_file(), text.as_bytes())
            .map_err(|err| format!("could not write config: {err}"))?;

        let setup = render::render_for(paths, &next).map_err(|err| format!("render failed: {err}"))?;
        setup.commit().map_err(|err| format!("config commit failed: {err}"))?;

        let client = ControllerClient::load(&paths.controller_file())
            .map_err(|err| format!("controller record unusable: {err}"))?;
        let expect = [Expectation::new("mode", serde_json::json!("rule"))];
        client
            .reload_configs(&paths.generated_config(), &expect)
            .map_err(|err| format!("reload read-back failed: {err}"))?;
        verify_proxy_upstream(&client, candidate)?;

        if let Err(err) = client.close_all_connections() {
            // Dropping the old sockets is best-effort: a failure here does not undo the verified switch.
            logs.guard(&format!("follow: dropping old connections: {err}"));
        }
        Ok(())
    }

    /// Restore the backed-up config and re-render/reload the previous upstream. The status stays explicit:
    /// `follow-failed` with the reason, never a silent "success".
    #[allow(clippy::too_many_arguments)]
    fn rollback_follow(
        &self,
        paths: &AppPaths,
        backup: Option<String>,
        follow: &mut FollowGuard,
        candidate: &FollowCandidate,
        status: &mut StatusSnapshot,
        logs: &Logs,
        reason: String,
    ) {
        logs.guard(&format!("follow to {} failed: {reason}; rolling back", candidate.label()));
        if let Some(old) = backup {
            let _ = atomic_write(&paths.config_file(), old.as_bytes());
            if let Ok(old_cfg) = LocalEgressConfig::from_json(&old) {
                if let Ok(setup) = render::render_for(paths, &old_cfg) {
                    let _ = setup.commit();
                    if let Ok(client) = ControllerClient::load(&paths.controller_file()) {
                        let _ = client.reload_configs(&paths.generated_config(), &[]);
                    }
                }
            }
        }
        status.follow_state = "follow-failed".to_string();
        status.follow_target = candidate.label();
        status.follow_message = format!("follow to {} failed; kept the previous upstream: {reason}", candidate.label());
        status.last_error = reason.clone();
        follow.set_in_flight(false);
    }

    fn start_core(
        &self,
        paths: &AppPaths,
        status: &mut StatusSnapshot,
        logs: &Logs,
        ledger: &mut Ledger,
        kind: CoreKind,
    ) -> Option<CoreProcess> {
        let mut spec = match &self.cfg.core_command {
            Some(command) => match CoreSpec::from_command_line(command, paths.root()) {
                Ok(spec) => spec,
                Err(err) => {
                    self.block(status, logs, format!("core command is unusable: {err}"));
                    return None;
                }
            },
            None => CoreSpec::for_core(paths.root(), kind),
        };
        // A lab stub is not chatty, but its output is just as useful when it refuses to bind.
        if spec.log.is_none() {
            spec.log = Some(core_proc::log_path(paths.root()));
        }
        logs.watcher(&format!(
            "starting core: {} (cwd {})",
            spec.command_line(),
            spec.cwd.display()
        ));
        match CoreProcess::start(&spec) {
            Ok(core) => {
                status.mihomo_pid = core.pid();
                logs.guard(&format!("core started, pid {}", core.pid()));
                // R2/L6: every spawn is counted with the gap to the previous one, so a restart storm is a
                // fact in the log instead of something a reader has to infer from timestamps.
                ledger.spawned(core.pid(), &logs.watcher);
                Some(core)
            }
            Err(err) => {
                self.block(status, logs, format!("core did not start: {err}"));
                None
            }
        }
    }

    /// Print the core's own last lines: the reason the controller port stayed shut is in there.
    fn dump_core_log(&self, paths: &AppPaths, logs: &Logs) {
        let path = core_proc::log_path(paths.root());
        for line in core_proc::tail_log(&path, 20) {
            logs.guard(&format!("mihomo: {line}"));
        }
    }

    fn wait_for_controller(
        &self,
        paths: &AppPaths,
        stop: &AtomicBool,
        status: &mut StatusSnapshot,
        logs: &Logs,
        core: Option<&CoreProcess>,
    ) -> bool {
        self.wait_for_controller_bounded(paths, stop, status, logs, core, None)
    }

    /// Same probe with an explicit K2 budget: `entering` never outlives the 30 s ceiling.
    fn wait_for_controller_bounded(
        &self,
        paths: &AppPaths,
        stop: &AtomicBool,
        status: &mut StatusSnapshot,
        logs: &Logs,
        core: Option<&CoreProcess>,
        budget: Option<Instant>,
    ) -> bool {
        let client = match ControllerClient::load(&paths.controller_file()) {
            Ok(client) => client,
            Err(err) => {
                self.block(status, logs, format!("controller record unusable: {err}"));
                return false;
            }
        };
        let mut deadline = Instant::now() + self.cfg.liveness_timeout;
        if let Some(budget) = budget {
            deadline = deadline.min(budget);
        }
        let mut last = String::from("no attempt made");
        while Instant::now() < deadline {
            if stop.load(Ordering::SeqCst) {
                self.block(status, logs, "stopped while waiting for the core".to_string());
                return false;
            }
            // A core that already exited will never bind: waiting out the rest of the budget only hides
            // the exit code and delays the honest state by fifteen seconds.
            if let Some(running) = core {
                if !running.is_running() {
                    let code = running
                        .exit_code()
                        .map_or_else(|| "unknown".to_string(), |code| code.to_string());
                    let reason = format!("core exited before the controller answered (code {code})");
                    self.block(status, logs, reason);
                    status.mihomo_pid = 0;
                    self.dump_core_log(paths, logs);
                    return false;
                }
            }
            match client.get_configs() {
                Ok(_) => return true,
                Err(err) => last = err.to_string(),
            }
            sleep_unless_stopped(self.cfg.poll * 2, stop);
        }
        self.block(
            status,
            logs,
            format!(
                "controller did not answer within {}s: {last}",
                self.cfg.liveness_timeout.as_secs()
            ),
        );
        // Still alive but mute: the core's own log says whether it is binding, parsing, or stuck on the TUN.
        self.dump_core_log(paths, logs);
        false
    }

    /// Prove the core is *carrying* traffic before anything is allowed to say "running".
    ///
    /// The controller answering is not enough. mihomo binds its 9090 listener even when the TUN create
    /// failed (`configure tun interface: Cannot create a file when that file already exists`), so the
    /// shipped check logged `recovery finished: controller answered` while the tunnel was absent and the
    /// connections list stayed at zero. Two independent facts are required now, both read from the machine:
    ///
    /// * the lines **this start** appended to `mihomo.log` (from the byte mark taken just before the
    ///   spawn, so an older run's error is never blamed on this one) carry no TUN start error;
    /// * the configured TUN adapter exists, is up, and holds an IPv4 address.
    ///
    /// A failed verification terminates the useless core and writes [`TUN_START_FAILED`] with a reason —
    /// never `running`, never `health: true`.
    fn verify_core_ready(
        &self,
        stop: &AtomicBool,
        core: &mut Option<CoreProcess>,
        check: ReadyCheck<'_>,
    ) -> bool {
        let ReadyCheck { paths, core: verifying_core, settings, status, logs, log_offset, tun_baseline, tun_healed, budget } = check;
        // R2/L5: a verifier that stood down must say so and why — a missing line would read as "verified".
        // The expected adapter name is taken from the core that is being verified: mihomo binds the
        // configured `tun.adapter_name` (`Meta` by default), while the fork writes `tun.device-id:
        // LocalEgress-TUN` in its translated YAML and never creates an adapter called `Meta`. Searching
        // for the wrong core's name can only report a healthy tunnel as absent (or a leftover as serving).
        let tun_name = expected_tun_adapter_name_for(settings, verifying_core);
        let core_name = verifying_core.as_str();
        let note = |result: &str, pairs: &[(&str, &str)]| {
            let line = verify_evidence_line(core_name, &tun_name, result, pairs);
            logs.watcher.write_line(&line).ok();
        };
        // A hermetic run spawns a stub core: it will never build the tunnel, and the adapter already on the
        // machine belongs to whatever real service is installed. Both rules are about the shipped core.
        if self.cfg.hermetic {
            note("skipped", &[("reason", "hermetic-run")]);
            return true;
        }
        // Hotspot compatibility yields the tunnel, but only *while it is yielding right now*. The config flag
        // (`supervisor.hotspot_compat`) says the feature is available and **defaults to on**, so reading it
        // here short-circuited this whole check on every install that never wrote the field — the core was
        // declared healthy within a second of answering 9090, one second before mihomo logged its TUN error.
        // The runtime flag is the only honest answer to "is the tunnel expected right now".
        if !tun_check_applies(status.hotspot_compat, settings.tun.enabled, &tun_name) {
            let reason = if status.hotspot_compat {
                "hotspot-yielding"
            } else if !settings.tun.enabled {
                "tun-disabled"
            } else {
                "no-adapter-name"
            };
            note("skipped", &[("reason", reason)]);
            return true;
        }

        // Nothing is accepted as healthy before the settle window ends, and the adapter — however healthy it
        // looks — only counts when it is not the one that was already on the machine before the spawn.
        let verified_from = Instant::now();
        let mut deadline = Instant::now() + TUN_SETTLE;
        if let Some(budget) = budget {
            deadline = deadline.min(budget);
        }
        let healthy_at = Instant::now() + TUN_LOG_SETTLE;
        let mut last_core_tun: Option<bool> = None;
        loop {
            if let Some(running) = core.as_ref() {
                if !running.is_running() {
                    let code = running.exit_code().map_or_else(|| "unknown".to_string(), |c| c.to_string());
                    note("failed", &[("reason", "core-exited"), ("code", &code)]);
                    self.fail_tun(
                        paths,
                        status,
                        logs,
                        core,
                        format!("{TUN_START_FAILED}: the core exited while creating the TUN adapter (code {code})"),
                    );
                    return false;
                }
            }
            if let Some(line) = tun_error_line(paths, log_offset) {
                note("failed", &[("reason", "core-log-tun-error"), ("line", &line)]);
                let reason = format!(
                    "{TUN_START_FAILED}: the core could not create the TUN adapter ({line}); \
                     a leftover adapter of the same name or a Wintun conflict blocks it"
                );
                self.dump_core_log(paths, logs);
                self.fail_tun(paths, status, logs, core, reason);
                return false;
            }
            // The core's own answer is the primary truth: mihomo rolls its TUN back when the create fails and
            // keeps serving 9090, so `/configs -> tun.enable=false` is the exact field signature of a core that
            // answers but carries nothing. The adapter table is the fallback when the controller is unreachable.
            let core_tun = core_tun_enabled(paths);
            if core_tun.is_some() {
                last_core_tun = core_tun;
            }
            if Instant::now() >= healthy_at {
                let now = adapter::find_by_name(&tun_name).ok().flatten();
                let current = now.as_ref().map(TunnelId::of);
                let is_up = now.as_ref().is_some_and(|info| info.is_up);
                let has_ipv4 = now.as_ref().is_some_and(|info| info.ipv4.is_some());
                let fresh = current
                    .as_ref()
                    .is_some_and(|id| tun_healed || !same_tunnel(tun_baseline.as_ref(), id));
                if tun_serving(tun_baseline.as_ref(), tun_healed, current.as_ref(), is_up, has_ipv4, core_tun) {
                    let identity = now.as_ref().map_or("none".to_string(), |info| format!("if{}", info.if_index));
                    note(
                        "ok",
                        &[
                            ("core-tun", core_tun.map_or("unknown", |on| if on { "true" } else { "false" })),
                            ("adapter", &identity),
                            ("baseline", if tun_baseline.is_some() { "present" } else { "none" }),
                            ("healed", if tun_healed { "1" } else { "0" }),
                        ],
                    );
                    return true;
                }
                if core_tun == Some(false) && !fresh {
                    note(
                        "failed",
                        &[("reason", "tun-enable-false"), ("adapter", if now.is_some() { "same-as-baseline" } else { "absent" })],
                    );
                    let reason = format!(
                        "{TUN_START_FAILED}: the core answers on the controller port but its own /configs \
                         reports tun.enable=false — the TUN inbound never came up (leftover adapter or a \
                         Wintun conflict), so no traffic can enter it"
                    );
                    self.dump_core_log(paths, logs);
                    self.fail_tun(paths, status, logs, core, reason);
                    return false;
                }
            }
            if Instant::now() >= deadline || stop.load(Ordering::SeqCst) {
                break;
            }
            sleep_unless_stopped(self.cfg.poll, stop);
        }

        let tun_word = match last_core_tun {
            Some(true) => "tun.enable=true".to_string(),
            Some(false) => "tun.enable=false".to_string(),
            None => "controller /configs unreachable".to_string(),
        };
        // T2.3: the timeout is written with every operand of the decision — this is the line the field needed
        // and did not have (2.3.0 logged `tun-state … reason=verify-failed` and nothing else). `tun.enable`'s
        // own reading, the adapter the table shows, whether it is the pre-spawn one, and how long it waited.
        let waited = verified_from.elapsed().as_millis();
        let observed = adapter::find_by_name(&tun_name).ok().flatten();
        let adapter_word = match &observed {
            Some(info) if same_tunnel(tun_baseline.as_ref(), &TunnelId::of(info)) => format!("same-as-baseline:if{}", info.if_index),
            Some(info) => format!("if{}", info.if_index),
            None => "absent".to_string(),
        };
        let up_word = observed.as_ref().map_or("-", |info| if info.is_up { "true" } else { "false" });
        let ipv4_word = match observed.as_ref().and_then(|info| info.ipv4) {
            Some(ipv4) => ipv4.to_string(),
            None => "-".to_string(),
        };
        note(
            "failed",
            &[
                ("reason", "not-serving"),
                ("core-tun", &tun_word),
                ("adapter", &adapter_word),
                ("up", up_word),
                ("ipv4", &ipv4_word),
                ("baseline", if tun_baseline.is_some() { "present" } else { "none" }),
                ("healed", if tun_healed { "1" } else { "0" }),
                ("waited", &format!("{waited}ms")),
            ],
        );
        let reason = match adapter::find_by_name(&tun_name) {
            Ok(Some(info)) if same_tunnel(tun_baseline.as_ref(), &TunnelId::of(&info)) => format!(
                "{TUN_START_FAILED}: adapters still shows the tunnel that existed before the start \
                 ('{tun_name}', ifIndex {}, up={}) and the core reports {tun_word}; the core never rebuilt \
                 the adapter, so the log is the only place the create failure is recorded",
                info.if_index, info.is_up
            ),
            Ok(Some(info)) => format!(
                "{TUN_START_FAILED}: the TUN adapter '{tun_name}' appeared (ifIndex {}) but is not serving \
                 (up={}, ipv4={:?}, {tun_word})",
                info.if_index, info.is_up, info.ipv4
            ),
            _ => format!(
                "{TUN_START_FAILED}: no TUN adapter named '{tun_name}' exists after the controller answered \
                 ({tun_word})"
            ),
        };
        self.dump_core_log(paths, logs);
        self.fail_tun(paths, status, logs, core, reason);
        false
    }

    /// Terminate a core that is up but serves no tunnel, and record the honest failure.
    ///
    /// `controller` is deliberately left alone: it really did answer, and hiding that would send the next
    /// reader hunting a dead port instead of the missing adapter. The state word and `lastError` carry the
    /// fault, and no view can read "running" out of the snapshot it publishes here.
    fn fail_tun(
        &self,
        paths: &AppPaths,
        status: &mut StatusSnapshot,
        logs: &Logs,
        core: &mut Option<CoreProcess>,
        reason: String,
    ) {
        if let Some(mut useless) = core.take() {
            let pid = useless.pid();
            useless.terminate();
            logs.guard(&format!("core {pid} terminated: it answered the controller but never served the TUN"));
        }
        status.mihomo_pid = 0;
        status.health = false;
        status.service = TUN_START_FAILED.to_string();
        status.recovery_blocked = true;
        status.recovery_blocked_reason = reason.clone();
        status.last_error = reason;
        self.publish(paths, status, logs);
    }

    /// Record a TUN failure that happened **before** any core was spawned, so the snapshot never claims a
    /// tunnel that was never attempted. Used when a leftover adapter could not be removed.
    fn record_tun_failure(
        &self,
        paths: &AppPaths,
        status: &mut StatusSnapshot,
        logs: &Logs,
        reason: String,
    ) {
        logs.guard(&format!("start refused: {reason}"));
        status.mihomo_pid = 0;
        status.controller = false;
        status.health = false;
        status.service = TUN_START_FAILED.to_string();
        status.recovery_blocked = true;
        status.recovery_blocked_reason = reason.clone();
        status.last_error = reason;
        self.publish(paths, status, logs);
    }

    /// Clear the leftovers that make the next core start fail, and report what is still there.
    ///
    /// Two leftovers exist, and the field log showed both at once: an orphan core of ours still holding the
    /// adapter, and the adapter itself (`Meta Tunnel`, `Up`, ifIndex 35) that a crash left behind. The core
    /// cannot reuse it — `CreateAdapter` fails with "file already exists" — so it is removed here, but only
    /// after proving no core of ours is running, and only when it is provably ours (exact name + a userspace
    /// tunnel description). Its stale default route goes first: the device will not leave while a route still
    /// pins it, and a `0.0.0.0/0` at metric 0 pointing at a dead tunnel is the reason half the machine's
    /// traffic disappears.
    ///
    /// A cleanup that was attempted and failed is **fatal to this start**: `blocked` carries the reason, and
    /// the caller must not spawn a core that is guaranteed to answer the controller while carrying nothing.
    fn heal_before_start(
        &self,
        paths: &AppPaths,
        settings: &LocalEgressConfig,
        logs: &Logs,
        trigger: &str,
        core: CoreKind,
    ) -> HealReport {
        // P0-2 (v5.0.1): the leftover adapter is the one **the core about to run** will create, not whatever
        // `tun.adapter_name` the app config still carries. A clash-rs run creates `LocalEgress-TUN`, so asking
        // for `Meta` walked straight into another product's Wintun node (field: `pnputil-remove-device:Meta`).
        let tun_name = le_core::config::tun_device_name(core, &settings.tun);
        // R2/L2: one entry line naming the trigger and the layers this run actually looked at. The exit line is
        // written at each decision point below, so "clean" always carries the evidence it was decided on.
        let note = |phase: &str, verdict: &str, basis: &str| {
            logs.watcher
                .write_line(&evidence::line(
                    "heal",
                    &[("phase", phase), ("trigger", trigger), ("verdict", verdict), ("basis", basis)],
                ))
                .ok();
        };
        note("enter", "checking", "adapter-table+pnp-table");
        self.reap_stray_cores(paths, logs);
        // The adapter table belongs to the machine, not to this run. A lab root (tests, a stub core) must not
        // pull an adapter out from under a real install that happens to be serving the same tunnel name.
        if self.cfg.hermetic || !has_shipped_core(paths) {
            note("exit", "skipped", if self.cfg.hermetic { "hermetic-run" } else { "no-shipped-core" });
            return HealReport {
                baseline: if settings.tun.enabled { tunnel_id(&tun_name) } else { None },
                healed: false,
                blocked: None,
            };
        }
        if !settings.tun.enabled {
            note("exit", "skipped", "tun-disabled");
            return HealReport::empty();
        }
        let name = tun_name;
        if name.is_empty() {
            note("exit", "skipped", "no-adapter-name");
            return HealReport::empty();
        }

        // A core of ours that survived the reap still owns whatever adapter it created; touching that adapter
        // would cut a live tunnel. Report it and leave it alone.
        if !stray_cores(paths).is_empty() {
            logs.guard("a core of ours is still running after the reap; the adapter is left untouched");
            note("exit", "leftover", "own-core-still-alive");
            return HealReport { baseline: tunnel_id(&name), healed: false, blocked: None };
        }

        let present = match adapter::find_by_name(&name) {
            Ok(found) => found,
            Err(err) => {
                logs.guard(&format!("adapter check before start failed: {err}"));
                None
            }
        };
        // The PnP table outlives the IP stack: a device node whose adapter already disappeared still holds the
        // name, and that is the state 2.2.15 walked straight into four times. Ask both tables.
        let device = match tun_heal::find_wintun_device(&name) {
            Ok(found) => found,
            Err(err) => {
                logs.guard(&format!("PnP check before the start failed: {err}"));
                None
            }
        };

        // A same-named adapter that is not a userspace tunnel is never ours to remove.
        if let Some(info) = present.as_ref() {
            if !adapter::is_our_tunnel(info, &name) {
                logs.guard(&format!(
                    "an adapter named '{}' exists but is not a userspace tunnel ({}); leaving it alone",
                    info.name, info.description
                ));
                note("exit", "foreign", &format!("name-held-by-non-tunnel:{}", info.description));
                return HealReport { baseline: Some(TunnelId::of(info)), healed: false, blocked: None };
            }
        }

        if present.is_none() && device.is_none() {
            // Both layers were asked and both said nothing is there — that is what "clean" is allowed to mean.
            note("exit", "clean", "adapter-none+pnp-none");
            return HealReport { baseline: None, healed: false, blocked: None };
        }
        let here = format!(
            "adapter={} pnp={}",
            present.as_ref().map_or("none".to_string(), |info| format!("if{}", info.if_index)),
            device.as_ref().map_or("none".to_string(), |dev| dev.instance_id.clone())
        );

        // R2/L4: every running core is recorded — our own included — with the rule that classified it. A line
        // that only named the refusals could not tell "another product held it" from "our own leftover did".
        let holders = tun_heal::foreign_core_holders(paths.root());
        for holder in tun_heal::core_holders(paths.root()) {
            logs.watcher
                .write_line(&evidence::line(
                    "holder",
                    &[
                        ("pid", &holder.pid.to_string()),
                        ("path", &holder.path),
                        ("rule", holder.rule),
                        ("verdict", if holder.foreign { "foreign" } else { "own" }),
                    ],
                ))
                .ok();
        }
        // A live core of another product holds the Wintun session: the name stays taken however often the
        // device node is removed, and killing that process is not this program's decision. Refuse and name it.
        if !holders.is_empty() {
            let reason = format!(
                "{TUN_START_FAILED}: another program holds the TUN adapter '{name}' ({}) and LocalEgress never \
                 kills it; stop that program, or give this install its own TUN name",
                holders.join("; ")
            );
            logs.guard(&format!("start refused: {reason}"));
            note("exit", "foreign", &format!("foreign-core-holds:{here}"));
            return HealReport { baseline: present.as_ref().map(TunnelId::of), healed: false, blocked: Some(reason) };
        }

        match (present.as_ref(), device.as_ref()) {
            (Some(info), _) => logs.guard(&format!(
                "leftover tunnel '{}' present before the start (ifIndex {}, up={}, ipv4={:?}); removing its \
                 default route and the adapter so the core can create a fresh one",
                info.name, info.if_index, info.is_up, info.ipv4
            )),
            (None, Some(dev)) => logs.guard(&format!(
                "leftover tunnel '{name}' is still enumerated in PnP ({}, status {}) although the IP stack no \
                 longer lists it; removing that device node",
                dev.instance_id, dev.status
            )),
            (None, None) => {}
        }

        if let Some(info) = present.as_ref() {
            let routes = tun_heal::remove_stale_default_routes(info.if_index);
            logs.guard(&format!("route cleanup: {}", routes.describe()));
        }
        let (removal, detail) = tun_heal::remove_stale_adapter_detailed(&name);
        // R2/L3: the `pnputil` call itself, with the exit code, the poll result and the helper's words. Account
        // is added only when it failed — that is when "which identity ran it" answers a question.
        let pnputil_verdict = match &removal {
            tun_heal::HealOutcome::Removed => "removed",
            tun_heal::HealOutcome::NotOurs => "not-ours",
            tun_heal::HealOutcome::Failed(_) => "failed",
        };
        let mut pairs = vec![
            ("cmd", format!("pnputil-remove-device:{name}")),
            ("exit", detail.exit.map_or_else(|| "none".to_string(), |code| code.to_string())),
            ("gone", if detail.gone { "1".to_string() } else { "0".to_string() }),
            ("waited", format!("{}ms", detail.waited_ms)),
            ("verdict", pnputil_verdict.to_string()),
            ("out", detail.output.clone()),
        ];
        if matches!(removal, tun_heal::HealOutcome::Failed(_)) {
            pairs.push(("account", evidence::service_account()));
        }
        let borrowed: Vec<(&str, &str)> = pairs.iter().map(|(key, value)| (*key, value.as_str())).collect();
        logs.watcher.write_line(&evidence::line("pnputil", &borrowed)).ok();
        logs.guard(&format!("adapter cleanup: {}", removal.describe()));
        let mut healed = false;
        let mut blocked = None;
        match removal {
            // Only a removal whose device node is confirmed gone counts: anything less and the next core hits
            // "file already exists" while the log claims the cleanup worked.
            tun_heal::HealOutcome::Removed => {
                healed = true;
                note("exit", "clean", &format!("removed-device-gone:{here}"));
            }
            tun_heal::HealOutcome::Failed(why) => {
                note("exit", "leftover", &format!("remove-failed:{here}"));
                blocked = Some(format!(
                    "{TUN_START_FAILED}: the leftover tunnel adapter '{name}' could not be removed, so a new core \
                     would only answer while carrying nothing: {why}"
                ));
            }
            tun_heal::HealOutcome::NotOurs => {
                note("exit", "foreign", &format!("cannot-prove-ours:{here}"));
                blocked = Some(format!(
                    "{TUN_START_FAILED}: an adapter or device named '{name}' is still present and LocalEgress \
                     cannot prove it is this install's Wintun tunnel; nothing was removed — check the Adapters \
                     page, then reboot or give this install its own TUN name"
                ));
            }
        }
        HealReport { baseline: tunnel_id(&name), healed, blocked }
    }

    /// Stop every live core whose image lives under this install's `bin\mihomo`, by exact path identity.
    ///
    /// The filter is the **path**, never the image name: another product's `mihomo.exe` outside this
    /// project's directory is not ours and is never touched. A pid that cannot be read is skipped.
    fn reap_stray_cores(&self, paths: &AppPaths, logs: &Logs) {
        // R2/L7: a start that finds a core already running records it and leaves the decision to the heal —
        // the line is the fact, the branch below is the action.
        let strays = stray_cores(paths);
        logs.watcher
            .write_line(&evidence::line("cutover", &[("phase", "start"), ("existing-core", &strays.len().to_string())]))
            .ok();
        for identity in strays {
            logs.guard(&format!(
                "reaping stray core pid {} ({}) left behind by an earlier run",
                identity.process_id, identity.process_path
            ));
            terminate_pid(identity.process_id);
        }
        // A killed process lingers while its handles unwind; the adapter check that follows must not mistake
        // that for a core of ours still running, or the leftover adapter would be left in place.
        for _ in 0..10 {
            if stray_cores(paths).is_empty() {
                return;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
    }

    fn block(&self, status: &mut StatusSnapshot, logs: &Logs, reason: String) {
        logs.guard(&format!("recovery blocked: {reason}"));
        status.health = false;
        status.controller = false;
        status.service = "recovery-required".to_string();
        status.recovery_blocked = true;
        status.recovery_blocked_reason = reason.clone();
        status.last_error = reason;
    }

    /// After a crash/kill, the journal's core may still be holding the TUN adapter. Reap **only** that one
    /// recorded process, and only when the live pid still matches the recorded image path and start ticks.
    /// The pid alone is never trusted: a recycled pid can be another application's proxy, and no image-name
    /// sweep may touch a process that is not ours.
    fn reap_orphan_core(&self, paths: &AppPaths, logs: &Logs) {
        let Some(text) = read_text(&paths.state_file()) else { return };
        let Ok(journal) = StateJournal::from_json(&text) else { return };
        let identity = journal.process_identity();
        if identity.is_empty() {
            return;
        }
        let pid = identity.process_id;
        let Some(live_path) = path_of(pid) else {
            logs.guard(&format!("orphan check: pid {pid} is gone; nothing to reap"));
            return;
        };
        if !live_path.eq_ignore_ascii_case(&identity.process_path) {
            logs.guard(&format!(
                "orphan check: pid {pid} now runs {live_path}, not {}; left alone",
                identity.process_path
            ));
            return;
        }
        let Some(live_ticks) = start_ticks(pid) else {
            logs.guard(&format!("orphan check: pid {pid} start time unreadable; left alone"));
            return;
        };
        if live_ticks != identity.process_start_utc_ticks {
            logs.guard(&format!("orphan check: pid {pid} was recycled (start time differs); left alone"));
            return;
        }
        logs.guard(&format!("reaping orphan core pid {pid} ({live_path}) from the crashed run"));
        terminate_pid(pid);
    }

    fn publish(&self, paths: &AppPaths, status: &mut StatusSnapshot, logs: &Logs) {
        status.time = local_stamp();
        status.lease_owner = LEASE_OWNER.to_string();
        let text = match serde_json::to_vec_pretty(status) {
            Ok(text) => text,
            Err(err) => {
                logs.guard(&format!("serialising status.json failed: {err}"));
                return;
            }
        };
        if let Err(err) = le_core::fsx::atomic_write(&paths.status_file(), &text) {
            logs.guard(&format!("writing status.json failed: {err}"));
        }
    }

    fn stop(
        &self,
        paths: AppPaths,
        settings: &LocalEgressConfig,
        active_core: CoreKind,
        lease: &mut Lease,
        core: Option<CoreProcess>,
        status: &mut StatusSnapshot,
        logs: &Logs,
        ledger: &mut Ledger,
    ) -> RunOutcome {
        logs.guard("stop requested: taking the core down first");
        // R2/L7: the stop request and the way the core goes are both evidence — an overlay upgrade that was
        // answered by the job object must be distinguishable from one where the core lingered.
        let core_exit = core.as_ref().map_or("none", |_| "job-object");
        logs.watcher
            .write_line(&evidence::line(
                "cutover",
                &[("phase", "stop"), ("request", self.cfg.stop_source), ("core-exit", core_exit)],
            ))
            .ok();
        ledger.tun(TunPhase::NotStarted, "service-stop", &logs.watcher);
        // Mark a graceful exit **before** the lease is released, and leave the flag on disk: the next
        // startup reads it and removes it. Deleting it here would make the next boot look like a crash.
        match mark_clean(&paths) {
            Ok(()) => {}
            Err(err) => logs.guard(&format!("could not write clean-exit flag: {err}")),
        }
        if let Some(mut core) = core {
            let pid = core.pid();
            core.terminate();
            logs.guard(&format!(
                "core {pid} terminated by its job object; still running afterwards: {}",
                core.is_running()
            ));
        }
        status.mihomo_pid = 0;
        status.health = false;
        status.controller = false;
        status.service = "stopped".to_string();
        status.lease_phase = LeasePhase::Releasing.as_str().to_string();
        // v5.1 P0: stopping is the last moment that can leave the machine clean. Killing the core drops its
        // Wintun instance but **not** the PnP node it registered, so 5.0 stopped with a live
        // `LocalEgress-TUN` node and a default route nobody carried — "only the internet, no LAN". Release
        // cleared the adapter and stop did not; now both do, through the same ownership-checked heal, which
        // refuses every foreign name (`Meta` included) before it touches anything.
        let cleared = tun_heal::remove_stale_adapter_detailed(&expected_tun_adapter_name_for(settings, active_core));
        let clear_word = match cleared.0 {
            tun_heal::HealOutcome::Removed => "removed",
            tun_heal::HealOutcome::NotOurs => "none",
            tun_heal::HealOutcome::Failed(_) => "failed",
        };
        logs.guard(&format!("stop: adapter clear: {clear_word}"));
        logs.watcher
            .write_line(&evidence::line("stop", &[("phase", "clean"), ("adapter", clear_word)]))
            .ok();
        // A cached answer outlives the tunnel: without this the first lookup after a stop still reads a
        // fake-ip that nothing answers for any more. Bounded, and a failure never blocks the stop.
        flush_dns_cache(logs);
        // The snapshot must stop claiming a tunnel: `adapter` and `phase` are exactly the two fields the
        // window reads to draw "已接管", and a stopped service that keeps them is a lie the screen believes.
        status.adapter = false;
        if status.takeover.phase != TakeoverState::Standby.as_str() {
            let stamp = local_stamp();
            status.takeover.set_state(TakeoverState::Standby, &stamp);
            status.takeover.reason.clear();
            status.takeover.step("stop: standby");
        }
        // v5.1: a stopped service must not leave a resolver policy behind that it wrote during a takeover.
        self.restore_parallel_dns(&paths, logs);
        // 6.1.0: nor the public-IPv6 block — stop, tray quit and shutdown all land here.
        self.restore_public_ipv6(status, logs);
        // 6.1.4: nor the DNS bypass block — stop, tray quit and shutdown all land here.
        self.restore_dns_bypass(status, logs);
        status.live.clear_for_standby();
        self.publish(&paths, status, logs);

        if let Err(err) = lease.release() {
            logs.guard(&format!("releasing the lease failed: {err}"));
            return RunOutcome::Failed(format!("releasing the lease failed: {err}"));
        }
        logs.guard("lease released; supervisor stopped");
        RunOutcome::Stopped
    }
}

/// The facts the heartbeat can see without touching machine state: whether the tunnel device is up, whether
/// the upstream socket answers, which preset and upstream the loaded config names, and which **physical**
/// adapter the traffic leaves through.
///
/// Why this exists: all five fields used to keep their defaults, and an empty `outboundInterface` made the
/// window fall back to the default route — which *is* the TUN, so it printed `Meta / 198.18.0.1` and
/// `route direct` while the tunnel was in fact carrying everything.
struct LiveState {
    /// `tun` block from the loaded config. The device name is not cached: it is derived from the core that
    /// is running right now (see [`le_core::config::tun_device_name`]), because a fork run never creates the
    /// mihomo-era `Meta` adapter the config still names.
    tun: le_core::config::TunConfig,
    upstream: UpstreamName,
    preset: String,
    /// Last measured physical egress; refreshed slowly because it walks the route table.
    outbound: String,
    outbound_at: Option<Instant>,
    /// Cached upstream socket, so a host name is not resolved on every beat.
    upstream_addr: Option<SocketAddr>,
    upstream_at: Option<Instant>,
    /// Fingerprint of `config/localegress.json` at the last read.
    ///
    /// The GUI hot-reloads by rewriting that file; before this, the supervisor kept reporting the upstream it
    /// booted with, so `activeUpstream` could stay on a port that nothing listened on any more.
    config_stamp: Option<ConfigStamp>,
}

/// Cheap identity of a file: `(mtime, length)`. Both move on every atomic write, so a rewrite is never missed
/// and an untouched file never triggers a re-read.
#[derive(Debug, Clone, PartialEq, Eq)]
struct ConfigStamp {
    modified: Option<std::time::SystemTime>,
    len: u64,
}

fn config_stamp(path: &Path) -> Option<ConfigStamp> {
    let meta = fs::metadata(path).ok()?;
    Some(ConfigStamp { modified: meta.modified().ok(), len: meta.len() })
}

/// `socks5 127.0.0.1:11808` — the same shape the C# build wrote into `activeUpstream`.
#[derive(Debug, Clone, PartialEq, Eq)]
struct UpstreamName {
    kind: &'static str,
    host: String,
    port: u16,
}

impl UpstreamName {
    fn from_config(cfg: &LocalEgressConfig) -> Self {
        Self { kind: cfg.upstream.kind.as_str(), host: cfg.upstream.host.clone(), port: cfg.upstream.port }
    }

    fn label(&self) -> String {
        format!("{} {}:{}", self.kind, self.host, self.port)
    }

    /// The socket to probe. An address literal costs nothing; a name resolves once and is cached.
    fn socket(&self) -> Option<SocketAddr> {
        if let Ok(ip) = self.host.parse::<Ipv4Addr>() {
            return Some(SocketAddr::new(IpAddr::V4(ip), self.port));
        }
        if let Ok(ip) = self.host.parse::<Ipv6Addr>() {
            return Some(SocketAddr::new(IpAddr::V6(ip), self.port));
        }
        use std::net::ToSocketAddrs;
        (self.host.as_str(), self.port).to_socket_addrs().ok()?.next()
    }
}

impl LiveState {
    fn new(settings: &LocalEgressConfig) -> Self {
        Self {
            tun: settings.tun.clone(),
            upstream: UpstreamName::from_config(settings),
            preset: settings.rules.preset.as_str().to_string(),
            outbound: String::new(),
            outbound_at: None,
            upstream_addr: None,
            upstream_at: None,
            config_stamp: None,
        }
    }

    /// Re-read `config/localegress.json` when it changed on disk. Returns true when new values were adopted.
    ///
    /// This is what makes a GUI hot-reload visible in the heartbeat: the GUI rewrites the file and pushes the
    /// rendered YAML to the core, and the supervisor has to follow, or `status.json` keeps naming the endpoint
    /// the service started with.
    fn refresh(&mut self, paths: &AppPaths) -> bool {
        let path = paths.config_file();
        let stamp = config_stamp(&path);
        // `None` means the file is gone (or unreadable); record that and keep the loaded values rather than
        // blanking the live state on a transient sharing violation.
        if stamp.is_none() {
            self.config_stamp = None;
            return false;
        }
        if stamp == self.config_stamp {
            return false;
        }
        let Some(cfg) = fs::read_to_string(&path)
            .ok()
            .and_then(|text| LocalEgressConfig::from_json(&text).ok())
        else {
            // A file caught mid-write (older builds, hand edits) is not a reason to forget the live facts.
            self.config_stamp = stamp;
            return false;
        };
        let upstream = UpstreamName::from_config(&cfg);
        let upstream_changed = upstream != self.upstream;
        self.tun = cfg.tun.clone();
        self.preset = cfg.rules.preset.as_str().to_string();
        self.upstream = upstream;
        if upstream_changed {
            // The cached socket belongs to the endpoint that was replaced.
            self.upstream_addr = None;
            self.upstream_at = None;
        }
        self.config_stamp = stamp;
        true
    }

    /// Refresh the five fields. Called once per heartbeat, before the hotspot tick owns `adapter`.
    ///
    /// Returns true when `config/localegress.json` had been rewritten since the previous beat.
    fn observe(
        &mut self,
        paths: &AppPaths,
        settings: &LocalEgressConfig,
        status: &mut StatusSnapshot,
        core: CoreKind,
    ) -> bool {
        let reloaded = self.refresh(paths);
        status.preset = self.preset.clone();
        status.active_upstream = self.upstream.label();
        // The live core, not the boot-time settings copy, names the device: a switch changes it mid-run.
        status.adapter = self.tunnel_is_up(core);

        // A 20 s cadence for the egress: the answer only changes when a NIC is plugged or a route moves.
        let now = Instant::now();
        let stale = match self.outbound_at {
            Some(at) => now.duration_since(at) > Duration::from_secs(20),
            None => true,
        };
        if stale {
            let measured = render::outbound_interface(settings);
            if !measured.is_empty() {
                self.outbound = measured;
            }
            self.outbound_at = Some(now);
        }
        status.outbound_interface = self.outbound.clone();

        status.upstream = self.upstream_answers(now);
        reloaded
    }

    fn tunnel_is_up(&self, core: CoreKind) -> bool {
        let name = le_core::config::tun_device_name(core, &self.tun);
        let name = name.trim();
        if name.is_empty() {
            return false;
        }
        match adapter::find_by_name(name) {
            Ok(Some(info)) => info.is_up && info.ipv4.is_some(),
            _ => false,
        }
    }

    /// A TCP connect to the upstream is the cheapest honest answer to "is the proxy socket listening".
    /// It says nothing about whether the upstream can carry traffic — `health` is the end-to-end probe.
    fn upstream_answers(&mut self, now: Instant) -> bool {
        let addr = match self.upstream_addr {
            Some(addr) => addr,
            None => match self.upstream.socket() {
                Some(addr) => {
                    self.upstream_addr = Some(addr);
                    self.upstream_at = Some(now);
                    addr
                }
                None => return false,
            },
        };
        if TcpStream::connect_timeout(&addr, UPSTREAM_PROBE_TIMEOUT).is_ok() {
            return true;
        }
        // A refused or dead address is also how a changed DHCP lease looks: forget the cached name, but
        // not more than once a minute, or a dead upstream would trigger a resolve on every beat.
        let ageing = match self.upstream_at {
            Some(at) => now.duration_since(at) > Duration::from_secs(60),
            None => true,
        };
        if ageing {
            self.upstream_addr = None;
        }
        false
    }
}

/// Hotspot compatibility as the supervisor runs it: the debounce from [`crate::hotspot`] plus the two things
/// it needs — the adapter table and a controller client.
///
/// Nothing here ever invents an address. The binding comes from the adapter that actually holds a
/// `192.168.137.x` address, and `Binding::new` refuses `0.0.0.0` before a request is built.
struct HotspotRuntime {
    machine: HotspotMachine,
    client: Option<ControllerClient>,
    port: u16,
    enabled: bool,
    /// The adapter name of the binding in force, for `status.json`'s `hotspotAdapter`.
    adapter_name: String,
    /// One line, once, when the feature is on but there is no controller to talk to.
    warned: bool,
}

impl HotspotRuntime {
    fn new(paths: &AppPaths, settings: &LocalEgressConfig, logs: &Logs) -> Self {
        let enabled = settings.hotspot_compat_enabled();
        let port = settings.supervisor.hotspot_proxy_port;
        let client = if enabled {
            match ControllerClient::load(&paths.controller_file()) {
                Ok(client) => Some(client),
                Err(err) => {
                    logs.guard(&format!(
                        "hotspot compat is enabled but the controller record is unusable ({err}); \
                         the mode will not engage until it is readable"
                    ));
                    None
                }
            }
        } else {
            None
        };
        Self { machine: HotspotMachine::new(), client, port, enabled, adapter_name: String::new(), warned: false }
    }

    fn tick(&mut self, status: &mut StatusSnapshot, logs: &Logs) {
        if !self.enabled {
            // The knob may have been turned off while the mode was active; `observe(None, false)` is what
            // produces the immediate exit in that case.
            if self.machine.phase() == Phase::Idle {
                return;
            }
            let action = self.machine.observe(None, false);
            self.apply(action, status, logs);
            return;        }

        let observed_adapter = le_core::win::adapter::hotspot().ok().flatten();
        let observed: Option<Binding> = observed_adapter
            .as_ref()
            .and_then(|adapter| hotspot::derive(adapter, self.port));
        let name = observed_adapter.map(|adapter| adapter.name).unwrap_or_default();

        let action = self.machine.observe(observed, true);
        if matches!(action, HotspotAction::Enter(_)) {
            self.adapter_name = name;
        }
        self.apply(action, status, logs);
    }

    fn apply(&mut self, action: HotspotAction, status: &mut StatusSnapshot, logs: &Logs) {
        match action {
            HotspotAction::None => {}
            HotspotAction::Enter(binding) => {
                let Some(client) = &self.client else {
                    if !self.warned {
                        self.warned = true;
                        logs.guard("hotspot detected but no controller client is available; not engaging");
                    }
                    self.machine.settled(false);
                    return;
                };
                match hotspot::engage(client, &binding) {
                    Ok(()) => {
                        self.machine.settled(true);
                        status.hotspot_compat = true;
                        status.hotspot_proxy = binding.endpoint();
                        status.hotspot_adapter = self.adapter_name.clone();
                        // By design, not a fault: the tunnel is gone and the phone proxy is the path.
                        status.adapter = false;
                        status.health = false;
                        logs.guard(&format!(
                            "hotspot compat on: {binding}; tun disabled, phone proxy listening, windows firewall rule \
                             {} scoped to {}",
                            le_core::win::firewall::rule_name(binding.port),
                            binding.cidr
                        ));
                    }
                    Err(err) => {
                        self.machine.settled(false);
                        logs.guard(&format!("hotspot compat engage failed: {err}"));
                        status.last_error = err;
                    }
                }
            }
            HotspotAction::Exit { port } => {
                let Some(client) = &self.client else {
                    // Without a client there is nothing to undo; the machine goes back to idle and the
                    // status keeps saying what is actually true (the core was never re-pointed).
                    self.machine.settled(true);
                    status.hotspot_compat = false;
                    status.hotspot_proxy.clear();
                    status.hotspot_adapter.clear();
                    return;
                };
                match hotspot::disengage(client, port) {
                    Ok(()) => {
                        self.machine.settled(true);
                        status.hotspot_compat = false;
                        status.hotspot_proxy.clear();
                        status.hotspot_adapter.clear();
                        logs.guard(&format!(
                            "hotspot compat off: tun re-enabled, phone proxy closed, firewall rule {} removed",
                            le_core::win::firewall::rule_name(port)
                        ));
                    }
                    Err(err) => {
                        self.machine.settled(false);
                        logs.guard(&format!("hotspot compat exit failed: {err}"));
                        status.last_error = err;
                    }
                }
            }
        }
    }

    /// Leave the machine the way we found it: an active binding is undone before the core is stopped.
    fn shutdown(&mut self, status: &mut StatusSnapshot, logs: &Logs) {
        let Some(active) = self.machine.active().cloned() else {
            return;
        };
        let Some(client) = &self.client else {
            return;
        };
        match hotspot::disengage(client, active.port) {
            Ok(()) => {
                logs.guard("hotspot compat cleaned up on shutdown");
                status.hotspot_compat = false;
                status.hotspot_proxy.clear();
                status.hotspot_adapter.clear();
            }
            Err(err) => logs.guard(&format!("hotspot compat cleanup failed: {err}")),
        }
        self.machine.reset();
    }
}

/// Identity of the machine's tunnel adapter: the PnP guid and the `if_index`.
///
/// `if_index` alone is not identity — Windows reuses the number (the field machine kept handing out 35 to
/// every rebuild), so a leftover and a fresh adapter looked the same and the verifier kept believing the
/// pre-existing adapter was the one this core had just created. The guid is stable per adapter, which is what
/// the PnP `SWD\WINTUN\{…}` instance id also ends with.
#[derive(Debug, Clone, PartialEq, Eq)]
struct TunnelId {
    guid: String,
    if_index: u32,
}

impl TunnelId {
    fn of(info: &adapter::AdapterInfo) -> Self {
        Self { guid: info.guid.clone(), if_index: info.if_index }
    }
}

/// True when `current` is the very adapter the baseline recorded.
///
/// A Wintun adapter re-created from the same name reuses the same guid, so a removal that was **confirmed**
/// (`HealReport::healed`) is the only honest way to call a same-guid adapter new; without that proof the
/// caller must treat it as the leftover.
fn same_tunnel(baseline: Option<&TunnelId>, current: &TunnelId) -> bool {
    baseline.is_some_and(|old| old.guid.eq_ignore_ascii_case(&current.guid) && old.if_index == current.if_index)
}

/// What the pre-start cleanup leaves behind, and whether a core may be spawned at all.
struct HealReport {
    /// The tunnel adapter present after the cleanup, by guid **and** index.
    baseline: Option<TunnelId>,
    /// True only when the adapter that carried this name was removed **and its device node was confirmed
    /// gone**. A re-created adapter with the same guid is then provably new.
    healed: bool,
    /// Set when a leftover that blocks the create could not be removed, or when another program holds it. The
    /// start must then be refused instead of spawning a core that is guaranteed to answer the controller
    /// while carrying nothing.
    blocked: Option<String>,
}

impl HealReport {
    fn empty() -> Self {
        Self { baseline: None, healed: false, blocked: None }
    }
}

/// The three log areas this component writes. Both use the clamped `log_rotate_mb` / `log_keep`.
struct Logs {    guard: RotatingLogger,
    watcher: RotatingLogger,
}
impl Logs {
    fn guard(&self, message: &str) {
        let _ = self.guard.write_line(message);
    }

    fn watcher(&self, message: &str) {
        let _ = self.watcher.write_line(message);
    }
}

/// The facts a start-time verification needs, bundled so the call site reads as one operation and the
/// argument list stays inside clippy's limit.
struct ReadyCheck<'a> {
    paths: &'a AppPaths,
    /// The core being verified. Never the boot-time settings.core copy: a switch or a takeover can run a
    /// different core than the one the service booted with, and each core names its own TUN device.
    core: CoreKind,
    settings: &'a LocalEgressConfig,
    status: &'a mut StatusSnapshot,
    logs: &'a Logs,
    /// Byte mark in `mihomo.log` taken just before the spawn: only lines after it belong to this start.
    log_offset: u64,
    /// The tunnel adapter present before the spawn, by guid and index. A serving adapter that is this very one
    /// is the leftover that was already there, not something this core created.
    tun_baseline: Option<TunnelId>,
    /// True when the cleanup confirmed the old adapter's device node is gone; a same-guid adapter is then new.
    tun_healed: bool,
    /// K2 ceiling for a takeover attempt; a verify that cannot finish before it rolls back.
    budget: Option<Instant>,
}

/// Where the running core choice came from. Only a default (fresh install or migrated absent field)
/// triggers H1's automatic rollback to mihomo when the fork fails its first boot; an explicit choice
/// is the operator's decision and is reported honestly instead.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CoreOrigin {
    FreshInstall,
    MigratedDefault,
    Explicit,
}

struct LoadedSettings {
    settings: LocalEgressConfig,
    migrations: Vec<String>,
    core_origin: CoreOrigin,
}

fn read_settings_loaded(paths: &AppPaths) -> LoadedSettings {
    // A missing or unreadable config is normal for a lab root: the defaults are the contract's defaults.
    // The clamp runs on every load, not only when the window writes: a hand edit of `wait_seconds: 0` or
    // `debounce_seconds: 0` must not turn the gate into a spin or a refusal.
    let text = read_text(&paths.config_file());
    let (mut settings, migrations) = match text.as_deref() {
        Some(text) => LocalEgressConfig::from_json_with_migrations(text).unwrap_or_default(),
        None => (LocalEgressConfig::default(), Vec::new()),
    };
    settings.normalize();
    let core_origin = match text.as_deref() {
        None => CoreOrigin::FreshInstall,
        Some(text) => match serde_json::from_str::<serde_json::Value>(text)
            .ok()
            .and_then(|value| value.get("core").map(|_| CoreOrigin::Explicit))
        {
            Some(origin) => origin,
            None => CoreOrigin::MigratedDefault,
        },
    };
    LoadedSettings { settings, migrations, core_origin }
}

fn read_settings(paths: &AppPaths) -> LocalEgressConfig {
    read_settings_loaded(paths).settings
}

/// H1: only a fork that was chosen by default rolls back automatically on first-boot failure.
fn default_core_rollback_needed(origin: CoreOrigin, active_core: CoreKind) -> Option<CoreKind> {
    matches!(origin, CoreOrigin::FreshInstall | CoreOrigin::MigratedDefault)
        .then_some(CoreKind::Mihomo)
        .filter(|_| active_core == CoreKind::ClashRs)
}

fn default_core_rollback_evidence_line(from: CoreKind, to: CoreKind, reason: &str) -> String {
    evidence::line(
        "core-switch",
        &[
            ("phase", "default-boot-rollback"),
            ("from", from.as_str()),
            ("to", to.as_str()),
            ("result", "rolled-back"),
            ("reason", reason),
        ],
    )
}

fn default_core_rollback_notice(target: CoreKind, reason: &str) -> String {
    format!("已回退 {}（默认 fork 核首启失败）：{}", target.as_str(), reason)
}

/// `data\core-switch-request.json`: `{"target":"mihomo"|"clash-rs","requestedAt":...,"requestedBy":...}`.
#[derive(Debug, Clone, Default)]
struct CoreSwitchRequest {
    target: CoreKind,
    requested_by: String,
    requested_at: String,
}

impl CoreSwitchRequest {
    fn from_json(text: &str) -> Option<Self> {
        let value: serde_json::Value = serde_json::from_str(text).ok()?;
        let target = value.get("target").and_then(serde_json::Value::as_str)?;
        let known = matches!(target.trim(), "mihomo" | "clash-rs");
        if !known {
            return None;
        }
        Some(Self {
            target: CoreKind::from_str_lossy(target),
            requested_by: value.get("requestedBy").and_then(serde_json::Value::as_str).unwrap_or_default().to_string(),
            requested_at: value.get("requestedAt").and_then(serde_json::Value::as_str).unwrap_or_default().to_string(),
        })
    }
}

/// Read and delete `data\core-switch-request.json` exactly once.
fn take_core_switch_request(path: &Path) -> Option<CoreSwitchRequest> {
    let text = read_text(path)?;
    let request = CoreSwitchRequest::from_json(&text);
    if let Err(err) = fs::remove_file(path) {
        eprintln!("le-service: could not consume {}: {err}", path.display());
    }
    request
}

/// Write the translated clash-rs config atomically, with the same SYSTEM/Administrators DACL the
/// mihomo file gets (it contains the controller secret).
fn write_translated_config(path: &Path, yaml: &str) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|err| format!("cannot create {}: {err}", parent.display()))?;
    }
    atomic_write(path, yaml.as_bytes()).map_err(|err| err.to_string())?;
    if let Some(detail) = le_core::win::acl::restrict_to_service_if_possible(path) {
        return Err(format!("{} was written but its permissions were not restricted: {detail}", path.display()));
    }
    Ok(())
}

/// Read and delete `data\recovery-request.json`. A request that cannot be parsed is still consumed: it was
/// written by an older component and will not become readable by leaving it there.
fn take_recovery_request(path: &Path) -> Option<RecoveryRequest> {
    let text = read_text(path)?;
    let request = RecoveryRequest::from_json(&text).unwrap_or_default();
    if let Err(err) = fs::remove_file(path) {
        // Refuse to loop forever on a request we cannot delete, but record the reason.
        eprintln!("le-service: could not consume {}: {err}", path.display());
    }
    Some(request)
}

/// The refusal key K3.3 records: device fingerprint + the leak combination it was refused for.
fn kill_decline_key(device_name: &str, trigger: &str) -> String {
    format!("{}|{}", kill_foreign::fingerprint(device_name), trigger)
}

/// Record the operator's "not this time" for one device + leak combination. Memory only: the `Vec` lives in the
/// supervisor loop, so a service restart clears it, as the card's "this session" wording promises.
fn record_kill_refusal(declined: &mut Vec<String>, device_name: &str, trigger: &str) {
    let key = kill_decline_key(device_name, trigger);
    if !declined.contains(&key) {
        declined.push(key);
    }
}

/// I1 reoffer: forget the refusals for this leak combination only, so the ordinary gate may decide again. A
/// refusal recorded for another leak combination (or another device) stays, and cooling / the hourly cap are
/// not touched here — they are evaluated by `kill_decision` on the next pass.
fn clear_kill_refusals(declined: &mut Vec<String>, trigger: &str) {
    let suffix = format!("|{trigger}");
    declined.retain(|key| !key.ends_with(&suffix));
}

/// Read and delete `data\kill-request.json` (j4.8). Same contract as the recovery request: an unparseable file
/// was written by an older component and is consumed rather than left to loop.
fn take_kill_request(path: &Path) -> Option<KillRequest> {
    let text = read_text(path)?;
    let request = KillRequest::from_json(&text).unwrap_or_default();
    if let Err(err) = fs::remove_file(path) {
        eprintln!("le-service: could not consume {}: {err}", path.display());
    }
    Some(request)
}

/// Unix milliseconds — the unit K6's two timers are recorded in.
fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|elapsed| elapsed.as_millis() as u64)
        .unwrap_or(0)
}

/// True when the per-item re-check word says this probe is no longer leaking. `untested` and `missing` are *not*
/// "cleared": a probe that did not run cannot prove the leak gone (K4.5).
fn recheck_no_leak(recheck: &str, probe: &str) -> bool {    recheck
        .split(',')
        .find_map(|entry| {
            let (name, verdict) = entry.split_once(':')?;
            (name.trim() == probe).then(|| verdict.trim().to_string())
        })
        .map(|verdict| verdict == "pass")
        .unwrap_or(false)
}

/// j4.8's success test (K4.5, corrected in 6.0.2): the takeover holds **only** if the core came up and every
/// probe that opened this kill reads `pass` in the re-check. Nothing else is consulted.
///
/// What it deliberately does *not* do: read the trigger set out of the re-check's own report (that set is empty
/// exactly when the kill worked), and count a probe that never triggered the kill. A `p2:untested` row — an IPv6
/// probe that could not run on this machine — must not roll back a `p7` kill that cleared itself.
fn kill_recovered(started: bool, trigger: &[String], recheck: &str) -> bool {
    started && !trigger.is_empty() && trigger.iter().all(|probe| recheck_no_leak(recheck, probe))
}

/// The probes' own evidence for the trigger leaks, `p2:<evidence>; p5:<evidence>` — the card quotes measurements
/// rather than adjectives (K2.4).
fn trigger_evidence(status: &le_core::audit::AuditStatus, trigger: &[String]) -> String {
    let Some(report) = status.last.as_ref() else { return String::new() };
    trigger
        .iter()
        .filter_map(|probe| {
            let id = match probe.as_str() {
                "p2" => le_core::audit::ProbeId::P2,
                "p5" => le_core::audit::ProbeId::P5,
                "p7" => le_core::audit::ProbeId::P7,
                _ => return None,
            };
            report
                .probe(id)
                .map(|result| format!("{}:{}", probe, tidy_text(&result.evidence)))
        })
        .collect::<Vec<_>>()
        .join("; ")
}

/// Collapse whitespace so one evidence field stays on one log line.
fn tidy_text(text: &str) -> String {
    let joined = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if joined.chars().count() > 220 {
        joined.chars().take(220).collect::<String>() + "…"
    } else {
        joined
    }
}

/// The audit's state word for an evidence line: `none` when the audit is off, what the table says otherwise.
fn audit_state_word(status: &StatusSnapshot) -> String {
    if status.audit.state.trim().is_empty() {
        "none".to_string()
    } else {
        status.audit.state.clone()
    }
}

/// The last report's tier for an evidence line, `none` before the first report.
fn audit_tier_word(status: &StatusSnapshot) -> String {
    status
        .audit
        .last
        .as_ref()
        .and_then(|report| report.tier)
        .map_or("none", |tier| tier.as_str())
        .to_string()
}

fn sleep_unless_stopped(total: Duration, stop: &AtomicBool) {
    let deadline = Instant::now() + total;
    while Instant::now() < deadline {
        if stop.load(Ordering::SeqCst) {
            return;
        }
        std::thread::sleep(Duration::from_millis(25).min(total));
    }
}

/// The first line this start appended to the core log that names a TUN create failure, if any.
fn tun_error_line(paths: &AppPaths, log_offset: u64) -> Option<String> {
    core_proc::log_since(paths.root(), log_offset)
        .into_iter()
        .find(|line| TUN_START_ERROR_MARKERS.iter().any(|marker| line.contains(marker)))
}

/// The adapter name a core is expected to create: mihomo renders `tun.interface-name` from the app config
/// (`Meta` by default, or a user-chosen name); the fork translation always overwrites that key with
/// `tun.device-id: LocalEgress-TUN`. Verification therefore cannot use one fixed name for both cores, and it
/// must ask with the core that is actually being verified — after a live switch the boot-time
/// `settings.core` copy no longer says which core the service runs.
fn expected_tun_adapter_name_for(settings: &LocalEgressConfig, core: CoreKind) -> String {
    le_core::config::tun_device_name(core, &settings.tun)
}

/// How long `ipconfig /flushdns` may take before it is abandoned. A stop is the last thing a user waits on;
/// a hung child must cost a log line, never the exit.
const DNS_FLUSH_TIMEOUT: Duration = Duration::from_millis(1500);

/// Clear the resolver cache once, bounded and non-fatal (v5.1 P0).
///
/// The tunnel's fake-ip answers live in the Windows cache and outlive the adapter: after a stop or a release
/// the next lookup still reads an address nothing answers for. `ipconfig /flushdns` is the same call the
/// window already makes for a hot-reload; here it belongs to the **end** of a tunnel, which is why it moved
/// into the service instead of staying a button.
#[cfg(windows)]
fn flush_dns_cache(logs: &Logs) {
    let mut child = match std::process::Command::new("ipconfig")
        .arg("/flushdns")
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
    {
        Ok(child) => child,
        Err(err) => {
            logs.guard(&format!("dns flush skipped: could not start ipconfig ({err})"));
            return;
        }
    };
    let started = Instant::now();
    loop {
        match child.try_wait() {
            Ok(Some(status)) => {
                let code = status.code().map_or_else(|| "signal".to_string(), |code| code.to_string());
                logs.guard(&format!("dns cache flushed (ipconfig /flushdns exit {code})"));
                return;
            }
            Ok(None) if started.elapsed() < DNS_FLUSH_TIMEOUT => std::thread::sleep(Duration::from_millis(25)),
            Ok(None) => {
                let _ = child.kill();
                let _ = child.wait();
                logs.guard(&format!(
                    "dns flush timed out after {} ms; child stopped",
                    DNS_FLUSH_TIMEOUT.as_millis()
                ));
                return;
            }
            Err(err) => {
                logs.guard(&format!("dns flush wait failed: {err}"));
                return;
            }
        }
    }
}

/// No resolver cache to clear off Windows; the call stays in the code path so the log still explains itself.
#[cfg(not(windows))]
fn flush_dns_cache(logs: &Logs) {
    logs.guard("dns flush skipped: only implemented on Windows");
}

/// One `verify` evidence line, with the core and the expected adapter name ahead of the detail pairs so
/// every reader can see which adapter this core was actually checked against.
fn verify_evidence_line(
    core: &str,
    tun_name: &str,
    result: &str,
    pairs: &[(&str, &str)],
) -> String {
    let mut all: Vec<(&str, &str)> = vec![("result", result), ("core", core), ("name", tun_name)];
    all.extend_from_slice(pairs);
    evidence::line("verify", &all)
}

/// Whether the tunnel check applies at all to this start.
///
/// The only way to skip it is **the runtime** hotspot-compat flag — the one that means "the phone owns the
/// tunnel right now". The config-level accessor (`hotspot_compat_enabled()`) is deliberately not consulted:
/// it says the feature is available and defaults to `true`, which is not the same statement.
fn tun_check_applies(runtime_hotspot_compat: bool, tun_enabled: bool, tun_name: &str) -> bool {
    !runtime_hotspot_compat && tun_enabled && !tun_name.trim().is_empty()
}

/// Whether the tunnel is genuinely serving, from two independent witnesses.
///
/// The core's own `/configs` answer wins whenever it is available: `tun.enable=false` is decisive, because a
/// core that failed its TUN create rolls the inbound back and keeps answering on 9090 — the exact field state
/// that produced "0 connections" behind a healthy-looking service. Only when the controller cannot be reached
/// does the adapter table become the witness, and then a serving tunnel must be **fresh** and must be `Up`
/// with an IPv4 address.
///
/// "Fresh" is `healed` **or** a different guid/index. `if_index` equality alone was not identity: the field
/// machine handed 35 to every rebuild, and a Wintun adapter re-created from the same name reuses its guid,
/// so the only proof of a new adapter is a removal that was confirmed to have taken the device node away.
#[allow(clippy::too_many_arguments)]
fn tun_serving(
    baseline: Option<&TunnelId>,
    healed: bool,
    current: Option<&TunnelId>,
    is_up: bool,
    has_ipv4: bool,
    core_tun: Option<bool>,
) -> bool {
    let fresh = |id: &TunnelId| healed || !same_tunnel(baseline, id);
    match core_tun {
        // The core rolled its TUN back: decisive, whatever the adapter table still shows.
        Some(false) => false,
        // The core says the inbound is up, and it is the one that created the adapter. Addresses may still be
        // settling, so `Up`/IPv4 are not demanded of this witness.
        Some(true) => current.is_some_and(fresh),
        // Controller unreachable — the adapter table is all there is, with the same freshness rule.
        None => current.is_some_and(|id| fresh(id) && is_up && has_ipv4),
    }
}

/// The core's own TUN switch: `Some(true)` when `/configs` says the inbound is up, `Some(false)` when the core
/// answers but has rolled it back, `None` when the controller record or the endpoint is unusable.
fn core_tun_enabled(paths: &AppPaths) -> Option<bool> {
    let client = ControllerClient::load(&paths.controller_file()).ok()?;
    let configs = client.get_configs().ok()?;
    configs
        .get("tun")
        .and_then(|tun| tun.get("enable"))
        .and_then(serde_json::Value::as_bool)
}

/// The tunnel adapter present right now, by guid and index, if it exists.
fn tunnel_id(name: &str) -> Option<TunnelId> {
    match adapter::find_by_name(name) {
        Ok(Some(info)) => Some(TunnelId::of(&info)),
        _ => None,
    }
}

/// True when this root carries either core binary a shipped install spawns. Only such a root may touch the
/// machine's adapter table: a lab root has no core of its own and would be acting on someone else's tunnel.
fn has_shipped_core(paths: &AppPaths) -> bool {
    [CoreKind::Mihomo, CoreKind::ClashRs]
        .iter()
        .any(|kind| paths.core_dir(*kind).join(match kind {
            CoreKind::Mihomo => "mihomo.exe",
            CoreKind::ClashRs => le_core::FORK_CORE_EXE,
        }).is_file())
}

/// Live cores of ours: images under `bin\mihomo\mihomo.exe` or `bin\clash-rs\LocalEgress-Engine.exe`.
fn stray_cores(paths: &AppPaths) -> Vec<le_core::journal::ProcessIdentity> {
    let mut out = Vec::new();
    for (dir, image) in [
        (paths.core_dir(CoreKind::Mihomo), "mihomo.exe"),
        (paths.core_dir(CoreKind::ClashRs), le_core::FORK_CORE_EXE),
    ] {
        match pids_under(&dir) {
            Ok(found) => out.extend(found.into_iter().filter(|id| {
                id.process_path.to_ascii_lowercase().ends_with(image)
            })),
            Err(_) => {}
        }
    }
    out
}

/// Confirm the active `Upstream` node really names the candidate endpoint. `/configs` does not carry the
/// selected proxy's server, so this reads the node directly; a mismatch means the switch did not land even
/// though the core accepted the reload.
fn verify_proxy_upstream(client: &ControllerClient, candidate: &FollowCandidate) -> Result<(), String> {
    let proxy = client.get_proxy("Upstream").map_err(|err| err.to_string())?;
    let server = proxy.get("server").and_then(serde_json::Value::as_str).unwrap_or_default();
    let port = proxy.get("port").and_then(serde_json::Value::as_u64).map(|p| p as u16);
    if server.eq_ignore_ascii_case(&candidate.host) && port == Some(candidate.port) {
        Ok(())
    } else {
        Err(format!(
            "active upstream is {server}:{:?}, expected {}",
            port,
            candidate.label()
        ))
    }
}

/// Terminate one pid already verified as ours by the caller. Best-effort: a closed handle or access
/// denial is logged by the caller's context, not retried here.
fn terminate_pid(pid: u32) {
    use windows_sys::Win32::Foundation::CloseHandle;
    use windows_sys::Win32::System::Threading::{OpenProcess, TerminateProcess, PROCESS_TERMINATE};
    // SAFETY: opening a terminate-only handle; the returned handle is closed below.
    let raw = unsafe { OpenProcess(PROCESS_TERMINATE, 0, pid) };
    if raw.is_null() {
        return;
    }
    // SAFETY: `raw` is a live handle; exit code 1 marks an intentional reaping stop.
    unsafe {
        let _ = TerminateProcess(raw, 1);
        CloseHandle(raw);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use le_core::fsx::atomic_write;

    /// 6.0.2 (field, image_68691a.png): the trigger was `p7`, the re-check read
    /// `p2:untested,p5:pass,p7:pass` — a clean kill — and the service rolled itself back with "the takeover did
    /// not clear the triggering leaks". Cause: the trigger set was computed after the re-check had replaced
    /// `audit.status.last`, so a leak-free re-check yielded an empty set and `!trigger.is_empty()` read as
    /// failure. The success test must judge only the probes that opened the gate.
    #[test]
    fn a_clean_recheck_of_a_p7_kill_is_not_rolled_back_by_an_unrelated_untested_probe() {
        let trigger = vec!["p7".to_string()];
        assert!(
            kill_recovered(true, &trigger, "p2:untested,p5:pass,p7:pass"),
            "p7 cleared itself; an untested p2 that never triggered the kill cannot force a rollback"
        );
        assert!(
            kill_recovered(true, &trigger, "p2:leak,p5:pass,p7:pass"),
            "only the triggering probe is judged, not every probe in the round"
        );
        // The two honest failures stay failures.
        assert!(
            !kill_recovered(true, &trigger, "p2:untested,p5:pass,p7:leak"),
            "a triggering probe still leaking must roll back"
        );
        assert!(
            !kill_recovered(true, &trigger, "p2:untested,p5:pass,p7:untested"),
            "an untested trigger proves nothing (K4.5), so it must roll back"
        );
        assert!(!kill_recovered(false, &trigger, "p2:pass,p5:pass,p7:pass"), "no core, no takeover");
        assert!(
            !kill_recovered(true, &[], "p2:pass,p5:pass,p7:pass"),
            "an empty trigger set cannot vouch for a kill"
        );
        // A mixed set still judges every member.
        let both = vec!["p2".to_string(), "p5".to_string()];
        assert!(kill_recovered(true, &both, "p2:pass,p5:pass,p7:untested"));
        assert!(
            kill_recovered(true, &both, "p2:pass,p5:pass,p7:leak"),
            "p7 is not in this trigger set, so its row is not read"
        );
        assert!(!kill_recovered(true, &both, "p2:pass,p5:leak,p7:pass"));
    }

    /// The boot-time form of the name question (no explicit live core): mihomo takes `tun.adapter_name`,
    /// the fork always creates `LocalEgress-TUN`.
    fn expected_tun_adapter_name(settings: &LocalEgressConfig) -> String {
        expected_tun_adapter_name_for(settings, settings.core)
    }

    /// P0-1 (v5.0.1): the takeover used to spawn into a local `spawned`, which `Drop for CoreProcess`
    /// terminates on return — the engine died within a second of `verify ok` while the loop's dead-core
    /// watchdog saw `core == None` and stayed silent. The slot itself is the contract, so it is pinned here.
    #[test]
    fn takeover_keeps_the_spawned_core_in_the_option_slot() {
        // `include_str!` keeps the checkout's CRLF, so normalise before matching an indented statement.
        let source = include_str!("supervisor.rs").replace("\r\n", "\n");
        let takeover = source
            .split("fn handle_takeover(")
            .nth(1)
            .and_then(|rest| rest.split("fn release_takeover(").next())
            .expect("the takeover block is in this file");
        assert!(
            takeover.contains("*core = self.start_core(paths, status, logs, ledger, active_core);"),
            "the takeover must keep the spawned core in `core`; a local binding is dropped and its job killed"
        );
        assert!(
            !takeover.contains("let spawned = self.start_core("),
            "a local `spawned` is dropped when handle_takeover returns, and Drop terminates the job"
        );
        assert!(
            takeover.contains("if core.is_none() {"),
            "the spawn gate must read the same slot the verifier will hold"
        );
        assert!(
            takeover.contains("verify_core_ready(\n                stop,\n                core,"),
            "verify must be handed the slot that owns the process, not a handle that is about to drop"
        );
    }

    /// P0-2 (v5.0.1): heal asked the machine for `settings.tun.adapter_name` while a clash-rs run creates
    /// `LocalEgress-TUN`, so it removed another product's Wintun node (`pnputil-remove-device:Meta`).
    #[test]
    fn heal_asks_for_the_tunnel_name_of_the_core_that_will_run() {
        let source = include_str!("supervisor.rs").replace("\r\n", "\n");
        let heal = source
            .split("fn heal_before_start(")
            .nth(1)
            .and_then(|rest| rest.split("fn ").next())
            .expect("the heal block is in this file");
        assert!(heal.contains("core: CoreKind,"), "heal must take the core that is about to run");
        assert!(
            heal.contains("let tun_name = le_core::config::tun_device_name(core, &settings.tun);"),
            "heal must ask the core-aware helper, never the raw config field"
        );
        assert!(
            !heal.contains("settings.tun.adapter_name"),
            "the config field is the mihomo-era name; one core-aware value only"
        );
        assert!(heal.contains("let name = tun_name;"), "baseline and name must read one value");
    }

    /// P0 (v5.1): a stop used to kill the core and nothing else, so the Wintun **node** outlived the process
    /// and the machine kept a default route nobody carried (`adapter=true`, `phase=taken-over` in a stopped
    /// snapshot). The body is asserted rather than executed: the real reminder shells out to `pnputil`.
    #[test]
    fn a_stop_clears_the_adapter_flushes_the_cache_and_stops_claiming_a_tunnel() {
        let source = include_str!("supervisor.rs").replace("\r\n", "\n");
        let stop = source
            .split("    fn stop(\n")
            .nth(1)
            .and_then(|rest| rest.split("RunOutcome::Stopped").next())
            .expect("the stop body is in this file");
        assert!(
            stop.contains("core: CoreKind,"),
            "stop must know which core's tunnel name to clear, not the boot-time copy"
        );
        assert!(
            stop.contains("tun_heal::remove_stale_adapter_detailed(&expected_tun_adapter_name_for(settings, active_core))"),
            "the adapter node must be cleared by the same ownership-checked heal release uses"
        );
        assert!(stop.contains("flush_dns_cache(logs);"), "the fake-ip answers must not outlive the tunnel");
        assert!(stop.contains("status.adapter = false;"), "a stopped snapshot may not claim an adapter");
        assert!(
            stop.contains("TakeoverState::Standby"),
            "a stopped snapshot may not keep saying `taken-over`"
        );
    }

    fn lab(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "le-r2-sup-{tag}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::SystemTime::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0)
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join("data")).expect("lab dir");
        dir
    }

    fn lab_cfg(root: &Path, tag: &str) -> SupervisorConfig {
        SupervisorConfig {
            root: root.to_path_buf(),
            mutex_name: format!(
                r"Global\LocalEgress.r2.sup.{tag}.{}.{}",
                std::process::id(),
                std::time::SystemTime::now()
                    .duration_since(std::time::SystemTime::UNIX_EPOCH)
                    .map(|d| d.as_nanos())
                    .unwrap_or(0)
            ),
            // A binary that certainly exists and that exits by itself keeps the test hermetic.
            core_command: Some(format!("\"{}\" --list", std::env::current_exe().expect("exe").display())),
            tick: Duration::from_millis(50),
            liveness_timeout: Duration::from_millis(300),
            poll: Duration::from_millis(10),
            stale_after: Duration::from_secs(90),
            // A stub core never builds the tunnel, and the real service may own the same adapter name.
            hermetic: true,
            stop_source: "test",
            pregate_readings: None,
        }
    }

    /// Read `status.json` for a lab root, or `None` while the supervisor is between the write and the rename.
    fn try_read_status(root: &Path) -> Option<StatusSnapshot> {
        let path = root.join("data").join("status.json");
        read_text(&path).and_then(|text| StatusSnapshot::from_json(&text).ok())
    }

    /// A lab root that should reach core startup must switch the audit gate off: with it on (the shipped
    /// default) a root with no upstream stands by by design, so the core never starts.
    fn audit_off(root: &Path) {
        fs::create_dir_all(root.join("config")).expect("config dir");
        atomic_write(
            &root.join("config").join("localegress.json"),
            br#"{"audit":{"enabled":false}}"#,
        )
        .expect("audit off");
    }

    #[test]
    fn a_config_that_defaults_hotspot_compat_on_does_not_skip_the_tun_check() {        // The shipped `localegress.json` never writes `supervisor.hotspot_compat`, and the accessor defaults
        // it to true. Reading that accessor inside the verifier is what let 2.2.13 and 2.2.14 call a dead TUN
        // healthy one second after the controller answered: the whole check was skipped, so `tun_baseline`
        // never ran and the `Start TUN listening error` line was never read.
        let settings = LocalEgressConfig::default();
        assert!(
            settings.hotspot_compat_enabled(),
            "the accessor really does default to on; that is why it must not gate the verifier"
        );
        assert!(settings.supervisor.hotspot_compat.is_none(), "the field is absent in a default config");
        // Only the runtime flag may skip the check, and with compat idle (false) verification still applies.
        assert!(tun_check_applies(false, true, "Meta"));
        assert!(!tun_check_applies(true, true, "Meta"));
        assert!(!tun_check_applies(false, false, "Meta"));
        assert!(!tun_check_applies(false, true, "   "));
    }

    #[test]
    fn verify_expects_the_adapter_name_of_the_core_it_is_checking() {
        // mihomo: the configured tun.adapter_name, which ships as Meta.
        let mut cfg = LocalEgressConfig::default();
        cfg.core = CoreKind::Mihomo; // explicit test setup; H1's default is now fork
        assert_eq!(cfg.core, CoreKind::Mihomo);
        assert_eq!(expected_tun_adapter_name(&cfg), "Meta");
        // mihomo still follows a user-chosen adapter name rendered into its YAML.
        cfg.tun.adapter_name = "MyTun".to_string();
        assert_eq!(expected_tun_adapter_name(&cfg), "MyTun");
        // fork: always LocalEgress-TUN, whatever tun.adapter_name the app config still carries.
        cfg.tun.adapter_name = "Meta".to_string();
        cfg.core = CoreKind::ClashRs;
        assert_eq!(expected_tun_adapter_name(&cfg), "LocalEgress-TUN");
    }

    #[test]
    fn verify_uses_the_core_being_verified_not_the_boot_copy() {
        // A config that still names mihomo (or was never rewritten) must not make a fork run look for `Meta`:
        // the device question is answered by the core the service is actually verifying.
        let mut cfg = LocalEgressConfig::default();
        cfg.core = CoreKind::Mihomo;
        assert_eq!(expected_tun_adapter_name_for(&cfg, CoreKind::ClashRs), "LocalEgress-TUN");
        assert_eq!(expected_tun_adapter_name_for(&cfg, CoreKind::Mihomo), cfg.tun.adapter_name);
    }

    #[test]
    fn verify_evidence_names_the_core_and_the_expected_adapter() {
        let mut cfg = LocalEgressConfig::default();
        cfg.core = CoreKind::Mihomo; // explicit test setup; H1's default is now fork
        let line = verify_evidence_line(
            cfg.core.as_str(),
            &expected_tun_adapter_name(&cfg),
            "ok",
            &[("core-tun", "true"), ("adapter", "if35"), ("baseline", "none"), ("healed", "0")],
        );
        assert_eq!(
            line,
            "verify result=ok core=mihomo name=Meta core-tun=true adapter=if35 baseline=none healed=0"
        );
        println!("SAMPLE {line}");

        cfg.core = CoreKind::ClashRs;
        let line = verify_evidence_line(
            cfg.core.as_str(),
            &expected_tun_adapter_name(&cfg),
            "ok",
            &[("core-tun", "true"), ("adapter", "if42"), ("baseline", "none"), ("healed", "0")],
        );
        assert_eq!(
            line,
            "verify result=ok core=clash-rs name=LocalEgress-TUN core-tun=true adapter=if42 baseline=none healed=0"
        );
        println!("SAMPLE {line}");

        // A fork that has not created its adapter is reported against LocalEgress-TUN, not Meta.
        let line = verify_evidence_line(
            cfg.core.as_str(),
            &expected_tun_adapter_name(&cfg),
            "failed",
            &[("reason", "not-serving"), ("adapter", "absent")],
        );
        assert_eq!(
            line,
            "verify result=failed core=clash-rs name=LocalEgress-TUN reason=not-serving adapter=absent"
        );
        println!("SAMPLE {line}");
    }

    fn tunnel(guid: &str, if_index: u32) -> TunnelId {
        TunnelId { guid: guid.to_string(), if_index }
    }

    const META_GUID: &str = "{0AFD3ED9-02C8-0811-124D-1682118B6574}";

    #[test]
    fn a_core_that_rolled_its_tun_back_is_never_serving() {
        // The field state: `/configs -> tun.enable=false` while the leftover adapter is still `Up` with an
        // address. Adapter evidence of any age or identity is worthless against the core's own answer.
        let old = tunnel(META_GUID, 35);
        assert!(!tun_serving(Some(&old), false, Some(&old), true, true, Some(false)));
        assert!(!tun_serving(None, false, Some(&old), true, true, Some(false)));
        assert!(!tun_serving(Some(&old), true, Some(&tunnel(META_GUID, 41)), true, true, Some(false)));
    }

    #[test]
    fn the_tunnel_counts_as_serving_only_when_it_is_provably_new() {
        let old = tunnel(META_GUID, 35);
        // A confirmed removal is the only proof a same-guid adapter is new: Wintun reuses the guid for a
        // rebuild from the same name, and Windows reuses the index (the field machine handed out 35 every time).
        assert!(tun_serving(Some(&old), true, Some(&tunnel(META_GUID, 35)), true, true, Some(true)));
        // Same guid, same index, no confirmed removal: that is the 2.2.15 false green, not a fresh adapter.
        assert!(!tun_serving(Some(&old), false, Some(&tunnel(META_GUID, 35)), true, true, Some(true)));
        // A different index is still a different adapter, even without the removal proof.
        assert!(tun_serving(Some(&old), false, Some(&tunnel(META_GUID, 41)), true, true, Some(true)));
        // Nothing appeared at all.
        assert!(!tun_serving(Some(&old), false, None, false, false, Some(true)));
        assert!(!tun_serving(None, false, None, false, false, Some(true)));
    }

    #[test]
    fn without_the_controller_the_adapter_table_decides() {
        let old = tunnel(META_GUID, 35);
        // A clean machine: any serving adapter is the one this core made.
        assert!(tun_serving(None, false, Some(&tunnel(META_GUID, 41)), true, true, None));
        // The pre-start adapter is the leftover itself, however healthy it looks.
        assert!(!tun_serving(Some(&old), false, Some(&old), true, true, None));
        // A confirmed removal makes a same-identity adapter believable again.
        assert!(tun_serving(Some(&old), true, Some(&old), true, true, None));
        // Not serving yet.
        assert!(!tun_serving(None, false, Some(&tunnel(META_GUID, 41)), false, true, None));
        assert!(!tun_serving(None, false, Some(&tunnel(META_GUID, 41)), true, false, None));
        assert!(!tun_serving(None, false, None, true, true, None));
    }

    #[test]
    fn identity_is_the_guid_and_the_index_together() {
        let old = tunnel(META_GUID, 35);
        assert!(same_tunnel(Some(&old), &old), "the very same id");
        assert!(
            !same_tunnel(Some(&old), &tunnel("{11111111-2222-3333-4444-555555555555}", 35)),
            "a different adapter on the recycled index is not the leftover"
        );
        assert!(
            !same_tunnel(Some(&old), &tunnel(META_GUID, 41)),
            "the same guid that came back on a new index is not the leftover"
        );
        assert!(!same_tunnel(None, &old), "no baseline is not a match");
    }

    #[test]
    fn the_heartbeat_fills_the_live_fields_instead_of_leaving_them_empty() {
        // The first real switch left these at their defaults: the window then fell back to the default
        // route (the TUN) and printed `Meta / 198.18.0.1` with `route direct`.
        let mut cfg = LocalEgressConfig::default();
        // v6.0.3: pin the core, or the assertion below is decided by the test machine rather than by the
        // config. `tun_device_name` takes the name from the core that runs, and the fork ignores
        // `tun.adapter_name` entirely — so with the default fork core this test asked about the *real*
        // `LocalEgress-TUN` adapter and failed on any machine where our tunnel happened to be up.
        cfg.core = CoreKind::Mihomo;
        cfg.tun.adapter_name = "le-r8-adapter-that-does-not-exist".to_string();
        cfg.upstream.host = "127.0.0.1".to_string();
        cfg.upstream.port = 1;
        let mut live = LiveState::new(&cfg);
        let mut status = StatusSnapshot::default();
        let paths = AppPaths::from_root(lab("live-fields"));

        live.observe(&paths, &cfg, &mut status, cfg.core);
        assert_eq!(
            status.active_upstream,
            format!("{} {}:{}", cfg.upstream.kind.as_str(), cfg.upstream.host, cfg.upstream.port)
        );
        assert!(!status.adapter, "there is no adapter by that name");
        assert!(!status.upstream, "nothing listens on port 1");
        // The egress is measured, not defaulted: on a machine with a usable NIC it names it, and it is never
        // the tunnel because `render::outbound_interface` filters virtual adapters out.
        assert_ne!(status.outbound_interface, cfg.tun.adapter_name);
    }

    #[test]
    fn a_listening_upstream_reads_as_reachable() {
        let listener = std::net::TcpListener::bind(("127.0.0.1", 0)).expect("bind");
        let port = listener.local_addr().expect("addr").port();
        let mut cfg = LocalEgressConfig::default();
        cfg.upstream.host = "127.0.0.1".to_string();
        cfg.upstream.port = port;
        let mut live = LiveState::new(&cfg);
        let mut status = StatusSnapshot::default();
        let paths = AppPaths::from_root(lab("live-reachable"));

        live.observe(&paths, &cfg, &mut status, cfg.core);

        assert!(status.upstream, "a listening socket must read as reachable");
        drop(listener);
    }

    /// The GUI hot-reloads by rewriting `config/localegress.json`. Before this, `LiveState` kept the config it
    /// booted with, so `activeUpstream` stayed on the old endpoint forever — the Overview card then disagreed
    /// with what the core was actually doing.
    #[test]
    fn a_hot_reloaded_config_replaces_the_upstream_the_service_booted_with() {
        let root = lab("hot-upstream");
        let paths = AppPaths::from_root(root.clone());
        fs::create_dir_all(root.join("config")).expect("config dir");
        atomic_write(
            &paths.config_file(),
            br#"{"version":1,"upstream":{"type":"socks5","host":"127.0.0.1","port":11808}}"#,
        )
        .expect("boot config");

        let booted = LocalEgressConfig::default();
        let mut live = LiveState::new(&booted);
        let mut status = StatusSnapshot::default();
        assert!(live.observe(&paths, &booted, &mut status, booted.core), "the first beat adopts the file on disk");
        assert_eq!(status.active_upstream, "socks5 127.0.0.1:11808");

        // No change, no re-read: the stamp is what makes the 2 s heartbeat cheap.
        assert!(!live.observe(&paths, &booted, &mut status, booted.core));

        // The window switched upstream. A distinct length keeps the change visible even on a coarse clock.
        atomic_write(
            &paths.config_file(),
            br#"{"version":1,"upstream":{"type":"http","host":"127.0.0.1","port":57777}}"#,
        )
        .expect("hot-reloaded config");
        assert!(live.observe(&paths, &booted, &mut status, booted.core), "the rewrite must be noticed");
        assert_eq!(
            status.active_upstream, "http 127.0.0.1:57777",
            "the heartbeat reports the endpoint the file names now, not the one it booted with"
        );

        // A garbage file (an older build's write, a hand edit) must not blank the live facts.
        atomic_write(&paths.config_file(), b"{ not json").expect("broken config");
        assert!(!live.observe(&paths, &booted, &mut status, booted.core));
        assert_eq!(status.active_upstream, "http 127.0.0.1:57777");
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn the_upstream_label_names_the_kind_and_the_socket() {
        let mut cfg = LocalEgressConfig::default();
        cfg.upstream.kind = le_core::config::UpstreamKind::Http;
        cfg.upstream.host = "127.0.0.1".to_string();
        cfg.upstream.port = 11808;
        let name = UpstreamName::from_config(&cfg);
        assert_eq!(name.label(), "http 127.0.0.1:11808");
        assert_eq!(name.socket().map(|addr| addr.port()), Some(11808), "a literal resolves without DNS");
    }

    #[test]
    fn a_second_instance_backs_off_without_writing() {
        let root = lab("busy");
        let cfg = lab_cfg(&root, "busy");
        let stop = AtomicBool::new(false);

        // The mutex is held by another thread: within one thread Windows grants a recursive acquire, so the
        // contention has to come from a second thread to model a second process.
        std::thread::scope(|scope| {
            let (ready_tx, ready_rx) = std::sync::mpsc::channel();
            let (release_tx, release_rx) = std::sync::mpsc::channel::<()>();
            let name = cfg.mutex_name.clone();
            scope.spawn(move || {
                let guard = le_core::win::mutex::NamedMutex::acquire(&name).expect("hold");
                ready_tx.send(()).expect("signal");
                let _ = release_rx.recv_timeout(Duration::from_secs(5));
                drop(guard);
            });
            ready_rx.recv_timeout(Duration::from_secs(5)).expect("holder ready");

            let outcome = Supervisor::new(cfg.clone()).run(&stop);
            assert!(matches!(outcome, RunOutcome::LeaseBusy(_)), "{outcome:?}");
            assert_eq!(outcome.exit_code(), 4);
            assert!(!root.join("data").join("status.json").exists(), "a loser writes nothing");
            let _ = release_tx.send(());
        });
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn a_missing_core_is_reported_as_blocked_not_healthy() {
        let root = lab("nocore");
        let mut cfg = lab_cfg(&root, "nocore");
        cfg.core_command = Some(format!("\"{}\"", root.join("missing-stub.exe").display()));
        audit_off(&root);
        let stop = AtomicBool::new(false);

        let outcome = std::thread::scope(|scope| {
            let handle = scope.spawn(|| Supervisor::new(cfg.clone()).run(&stop));
            // v6.1.0: poll for the "no core" verdict instead of trusting one 300 ms read, and stop + join
            // before asserting — a panic inside `scope` left `stop` false and turned a failure into a hang.
            let deadline = std::time::Instant::now() + Duration::from_secs(20);
            let mut status = try_read_status(&root);
            while !status.as_ref().is_some_and(|s| s.recovery_blocked)
                && std::time::Instant::now() < deadline
            {
                std::thread::sleep(Duration::from_millis(100));
                status = try_read_status(&root);
            }
            stop.store(true, Ordering::SeqCst);
            let joined = handle.join().expect("supervisor thread");

            let status = status.expect("status.json was readable at some point");
            assert!(status.recovery_blocked, "{status:?}");
            assert!(!status.health, "must not claim health without a core");
            assert!(status.recovery_blocked_reason.contains("core did not start"), "{status:?}");
            assert_eq!(status.lease_id.len(), 32);
            assert_eq!(status.lease_owner, LEASE_OWNER);
            joined
        });
        assert_eq!(outcome, RunOutcome::Stopped);

        let final_status = StatusSnapshot::from_json(
            &read_text(&root.join("data").join("status.json")).expect("final status"),
        )
        .expect("parses");
        assert_eq!(final_status.lease_phase, "RELEASING");
        assert_eq!(final_status.service, "stopped");
        assert_eq!(final_status.mihomo_pid, 0);
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn a_recovery_request_is_consumed_once() {
        let root = lab("recovery");
        let request = root.join("data").join("recovery-request.json");
        atomic_write(&request, br#"{"requestedAt":"2026-12-20 19:00:00","requestedBy":"gui"}"#)
            .expect("seed");
        let taken = take_recovery_request(&request).expect("consumed");
        assert_eq!(taken.requested_by, "gui");
        assert!(!request.exists(), "the drop file is deleted");
        assert!(take_recovery_request(&request).is_none(), "and only consumed once");
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn h1_absent_core_migrates_to_fork_while_explicit_mihomo_is_untouched() {
        let root = lab("h1-migrate");
        let paths = AppPaths::from_root(&root);
        fs::create_dir_all(paths.config_file().parent().unwrap()).unwrap();
        // Missing `core` and missing `dns.agent_compat.enabled`: both migrate to the 3.0 default and log.
        fs::write(&paths.config_file(), r#"{"version":1,"tun":{"mtu":1400}}"#).unwrap();
        let loaded = read_settings_loaded(&paths);
        assert_eq!(loaded.settings.core, CoreKind::ClashRs);
        assert!(loaded.settings.dns.agent_compat.enabled);
        assert_eq!(loaded.core_origin, CoreOrigin::MigratedDefault);
        assert!(loaded.migrations.iter().any(|line| line == "config-migrate field=core from=absent to=clash-rs"));
        assert!(loaded.migrations.iter().any(|line| line.contains("dns.agent_compat.enabled")));

        // Explicit mihomo (and explicit compat off) is an operator choice: no migration line, no overwrite.
        fs::write(
            &paths.config_file(),
            r#"{"version":1,"core":"mihomo","dns":{"agent_compat":{"enabled":false}}}"#,
        )
        .unwrap();
        let explicit = read_settings_loaded(&paths);
        assert_eq!(explicit.settings.core, CoreKind::Mihomo);
        assert!(!explicit.settings.dns.agent_compat.enabled);
        assert_eq!(explicit.core_origin, CoreOrigin::Explicit);
        assert!(explicit.migrations.is_empty(), "{:?}", explicit.migrations);
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn h1_default_fork_boot_failure_rolls_back_to_mihomo_but_explicit_does_not() {
        assert_eq!(default_core_rollback_needed(CoreOrigin::FreshInstall, CoreKind::ClashRs), Some(CoreKind::Mihomo));
        assert_eq!(default_core_rollback_needed(CoreOrigin::MigratedDefault, CoreKind::ClashRs), Some(CoreKind::Mihomo));
        assert_eq!(default_core_rollback_needed(CoreOrigin::Explicit, CoreKind::ClashRs), None);
        assert_eq!(default_core_rollback_needed(CoreOrigin::MigratedDefault, CoreKind::Mihomo), None);
        let line = default_core_rollback_evidence_line(CoreKind::ClashRs, CoreKind::Mihomo, "verify-failed: LocalEgress-TUN absent");
        assert_eq!(
            line,
            "core-switch phase=default-boot-rollback from=clash-rs to=mihomo result=rolled-back reason=verify-failed:_LocalEgress-TUN_absent"
        );
        let notice = default_core_rollback_notice(CoreKind::Mihomo, "verify-failed");
        assert_eq!(notice, "已回退 mihomo（默认 fork 核首启失败）：verify-failed");
        println!("SAMPLE {line}");
        println!("SAMPLE {notice}");
    }

    #[test]
    fn a_missing_config_falls_back_to_contract_defaults() {
        let root = lab("config");
        let settings = read_settings(&AppPaths::from_root(&root));
        assert_eq!(settings.supervisor.log_rotate_mb, 10);
        assert!((1..=20).contains(&settings.supervisor.log_keep));
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn system_http_sys_listeners_are_skipped_as_candidates() {
        let system = TcpListenerInfo {
            address: "127.0.0.1".into(),
            port: 13508,
            pid: Supervisor::SYSTEM_HTTP_PID,
            process: Some("System".into()),
        };
        let other = TcpListenerInfo {
            address: "127.0.0.1".into(),
            port: 7897,
            pid: 1234,
            process: Some("nvcontainer.exe".into()),
        };
        assert!(Supervisor::is_system_endpoint(&system));
        assert!(!Supervisor::is_system_endpoint(&other));
    }

    /// The false-green this release fixes: a crashed run's TUN error stays in `mihomo.log` forever, so the
    /// verifier must read only the bytes this start appended. A mark taken before the spawn is the boundary.
    #[test]
    fn a_failed_tun_is_read_from_this_start_only_never_from_an_earlier_run() {
        let root = lab("r13-tunlog");
        let paths = AppPaths::from_root(root.clone());
        let log = crate::core_proc::log_path(&root);
        fs::create_dir_all(log.parent().expect("log dir")).expect("log dir");
        fs::write(&log, "level=error msg=\"Start TUN listening error: configure tun interface\"\n")
            .expect("seed the old failure");

        let mark = crate::core_proc::log_size(&root);
        assert!(
            tun_error_line(&paths, mark).is_none(),
            "an earlier run's failure must never be blamed on the core started now"
        );

        let mut file = std::fs::OpenOptions::new().append(true).open(&log).expect("open for append");
        use std::io::Write as _;
        file.write_all(b"level=error msg=\"configure tun interface: Cannot create a file when that file already exists\"\n")
            .expect("append this start's failure");
        let line = tun_error_line(&paths, mark).expect("this start's failure is detected");
        assert!(line.contains("configure tun interface"), "{line}");

        let _ = fs::remove_dir_all(&root);
    }

    /// A rotated log is shorter than the mark; every line in it is new and must be scanned, not skipped.
    #[test]
    fn a_rotated_log_is_read_from_the_top() {
        let root = lab("r13-rotate");
        let paths = AppPaths::from_root(root.clone());
        let log = crate::core_proc::log_path(&root);
        fs::create_dir_all(log.parent().expect("log dir")).expect("log dir");
        fs::write(&log, "Start TUN listening error\n").expect("write");

        // The mark claims a far larger file; the file on disk is smaller, so it was rotated.
        let line = tun_error_line(&paths, 1_000_000).expect("the rotated file is still scanned");
        assert!(line.contains("Start TUN listening error"), "{line}");
        let _ = fs::remove_dir_all(&root);
    }

    /// The gate really waits, then stands by with the reason the handshake gave — and never spawns a core.
    #[test]
    fn a_dead_upstream_waits_then_stands_by_with_the_reason() {
        let root = lab("gate-dead-upstream");
        let cfg = lab_cfg(&root, "gate-dead-upstream");
        fs::create_dir_all(root.join("config")).expect("config dir");
        atomic_write(
            &root.join("config").join("localegress.json"),
            br#"{"upstream":{"type":"socks5","host":"127.0.0.1","port":41119},"audit":{"wait_seconds":1}}"#,
        )
        .expect("config");
        let stop = AtomicBool::new(false);

        std::thread::scope(|scope| {
            let handle = scope.spawn(|| Supervisor::new(cfg.clone()).run(&stop));
            // v6.1.0: the dead upstream is settled by the checker, not by a sleep. A fixed 2.5 s read raced the
            // check under load, and — worse — a panic in here left `stop` false inside `scope`, so a failed
            // assertion read as a hang instead of a failure. So: poll (tolerating the moment the file is being
            // replaced), stop, join, and only then assert. A broken gate now fails fast and says why.
            let deadline = std::time::Instant::now() + Duration::from_secs(20);
            let mut status = try_read_status(&root);
            while !status.as_ref().is_some_and(|s| s.audit.state == "upstream-down")
                && std::time::Instant::now() < deadline
            {
                std::thread::sleep(Duration::from_millis(100));
                status = try_read_status(&root);
            }
            stop.store(true, Ordering::SeqCst);
            let joined = handle.join().expect("supervisor thread");

            let status = status.expect("status.json was readable at some point");
            assert_eq!(status.audit.state, "upstream-down", "{status:?}");
            assert!(!status.health);
            assert_eq!(status.mihomo_pid, 0, "a failed gate never spawns a core");
            joined
        });
        let _ = fs::remove_dir_all(&root);
    }

    /// v6.1.1: a hit on the network pre-gate stands by and spawns nothing — the whole point of the gate.
    #[test]
    fn a_pregate_hit_stands_by_without_spawning_a_core() {
        let root = lab("gate-pregate-hit");
        let mut cfg = lab_cfg(&root, "gate-pregate-hit");
        audit_off(&root);
        cfg.pregate_readings = Some(PregateReadings {
            ours: "LocalEgress-TUN".to_string(),
            default_route_device: "Meta".to_string(),
            foreign_tun_device: "Meta".to_string(),
            dns: vec![
                ("以太网".to_string(), "192.168.1.1".to_string()),
                ("Meta".to_string(), "198.18.0.2".to_string()),
            ],
        });
        let stop = AtomicBool::new(false);

        std::thread::scope(|scope| {
            let handle = scope.spawn(|| Supervisor::new(cfg.clone()).run(&stop));
            let deadline = std::time::Instant::now() + Duration::from_secs(20);
            let mut status = try_read_status(&root);
            while !status.as_ref().is_some_and(|s| !s.takeover.reason.is_empty())
                && std::time::Instant::now() < deadline
            {
                std::thread::sleep(Duration::from_millis(100));
                status = try_read_status(&root);
            }
            stop.store(true, Ordering::SeqCst);
            let joined = handle.join().expect("supervisor thread");

            let status = status.expect("status.json was readable at some point");
            assert_eq!(status.takeover.phase, "standby", "{status:?}");
            assert!(status.takeover.reason.contains("先删掉对面 TUN 再接管"), "{}", status.takeover.reason);
            assert!(
                status.takeover.steps.iter().any(|step| step == "pregate: foreign-tun-up"),
                "{:?}",
                status.takeover.steps
            );
            assert!(!status.health, "standby is not health");
            assert_eq!(status.mihomo_pid, 0, "a pre-gate hit never spawns a core");
            joined
        });
        let _ = fs::remove_dir_all(&root);
    }

    /// v6.1.1: the other half of the gate — a clean reading lets the boot path proceed to the spawn (here a
    /// missing stub, so the run ends in the existing "core did not start" verdict, not in pre-gate standby).
    #[test]
    fn a_clear_pregate_lets_the_boot_spawn_proceed() {
        let root = lab("gate-pregate-clear");
        let mut cfg = lab_cfg(&root, "gate-pregate-clear");
        audit_off(&root);
        cfg.core_command = Some(format!("\"{}\"", root.join("missing-stub.exe").display()));
        cfg.pregate_readings = Some(PregateReadings {
            ours: "LocalEgress-TUN".to_string(),
            default_route_device: "以太网".to_string(),
            foreign_tun_device: String::new(),
            dns: vec![("以太网".to_string(), "192.168.1.1".to_string())],
        });
        let stop = AtomicBool::new(false);

        std::thread::scope(|scope| {
            let handle = scope.spawn(|| Supervisor::new(cfg.clone()).run(&stop));
            let deadline = std::time::Instant::now() + Duration::from_secs(20);
            let mut status = try_read_status(&root);
            while !status.as_ref().is_some_and(|s| s.recovery_blocked)
                && std::time::Instant::now() < deadline
            {
                std::thread::sleep(Duration::from_millis(100));
                status = try_read_status(&root);
            }
            stop.store(true, Ordering::SeqCst);
            let joined = handle.join().expect("supervisor thread");

            let status = status.expect("status.json was readable at some point");
            assert!(status.recovery_blocked, "{status:?}");
            assert!(status.takeover.reason.is_empty(), "no pre-gate reason on a clear reading: {}", status.takeover.reason);
            assert!(
                status.takeover.steps.iter().any(|step| step == "pregate: clear"),
                "{:?}",
                status.takeover.steps
            );
            joined
        });
        let _ = fs::remove_dir_all(&root);
    }

    /// Core-switch requests are consumed once and only a known target is honoured.
    #[test]
    fn core_switch_request_is_consumed_once_and_refuses_unknown_targets() {
        let root = lab("core-switch-request");
        let paths = AppPaths::from_root(&root);
        let path = paths.core_switch_request_file();
        atomic_write(
            &path,
            br#"{"target":"clash-rs","requestedBy":"gui","requestedAt":"2026-12-29 09:30:00"}"#,
        )
        .expect("write");
        let first = take_core_switch_request(&path).expect("parses");
        assert_eq!(first.target, CoreKind::ClashRs);
        assert_eq!(first.requested_by, "gui");
        assert_eq!(first.requested_at, "2026-12-29 09:30:00");
        assert!(take_core_switch_request(&path).is_none(), "consumed exactly once");

        atomic_write(&path, br#"{"target":"unknown-core"}"#).expect("write");
        assert!(take_core_switch_request(&path).is_none(), "unknown target refused");
        assert!(!path.exists());
        let _ = fs::remove_dir_all(&root);
    }

    /// The heal chain recognises an install carrying either core binary.
    #[test]
    fn both_core_binaries_count_as_a_shipped_core() {
        let root = lab("shipped-core");
        let paths = AppPaths::from_root(&root);
        assert!(!has_shipped_core(&paths));
        for kind in [CoreKind::Mihomo, CoreKind::ClashRs] {
            let dir = paths.core_dir(kind);
            fs::create_dir_all(&dir).expect("dir");
            fs::write(dir.join(match kind {
                CoreKind::Mihomo => "mihomo.exe",
                CoreKind::ClashRs => le_core::FORK_CORE_EXE,
            }), b"stub").expect("binary");
            assert!(has_shipped_core(&paths));
            fs::remove_dir_all(&dir).expect("cleanup");
        }
        let _ = fs::remove_dir_all(&root);
    }

    /// I1: a refusal is memory-only, scoped to one device + leak combination; reoffer clears only this
    /// leak's refusals so the ordinary gate decides again (another leak's refusal stays put).
    #[test]
    fn i1_refusal_is_session_only_and_reoffer_clears_only_this_leak() {
        let mut declined: Vec<String> = Vec::new();
        record_kill_refusal(&mut declined, "Meta Tunnel", "p2+p5");
        record_kill_refusal(&mut declined, "Meta Tunnel", "p2+p5");
        record_kill_refusal(&mut declined, "Meta Tunnel", "p5");
        record_kill_refusal(&mut declined, "Tailscale", "p5");
        assert_eq!(declined.len(), 3, "duplicate refusal for the same pair is recorded once");
        assert_eq!(declined[0], "meta tunnel|p2+p5");

        // While refused, the gate for p2+p5 closes with `silenced` even when a foreign path device exists.
        let open = le_core::audit::KillGate {
            trigger_leaks: vec!["p2".to_string(), "p5".to_string()],
            foreign_devices: 1,
            upstream_up: true,
            ..Default::default()
        };
        let silenced = le_core::audit::KillGate { silenced: true, ..open.clone() };
        assert_eq!(
            le_core::audit::kill_decision(&silenced),
            le_core::audit::KillDecision::Skip("silenced")
        );

        // Re-offer for p2+p5: only that leak's refusals go; the p5-only and other-device records stay.
        clear_kill_refusals(&mut declined, "p2+p5");
        assert_eq!(declined, vec!["meta tunnel|p5".to_string(), "tailscale|p5".to_string()]);
        // And the same gate is open again — cooling / the cap were never bypassed, they were not part of this.
        assert_eq!(le_core::audit::kill_decision(&open), le_core::audit::KillDecision::Offer);

        // A capped or cooling gate still blocks after reoffer: reoffer does not jump the timers.
        let cooling = le_core::audit::KillGate { cooling: true, ..open.clone() };
        assert_eq!(
            le_core::audit::kill_decision(&cooling),
            le_core::audit::KillDecision::Skip("cooling")
        );
        let capped = le_core::audit::KillGate { capped: true, ..open.clone() };
        assert_eq!(
            le_core::audit::kill_decision(&capped),
            le_core::audit::KillDecision::Skip("capped")
        );
    }

    /// I1: the window's four decisions parse from the request file; an approved request keeps the device id
    /// the offer named so `handle_kill` can refuse anything else as `no-offer-for-this-device`.
    #[test]
    fn i1_kill_request_words_round_trip() {
        for word in ["approved", "rejected", "restore", "reoffer"] {
            let text = format!(
                r#"{{"decision":"{word}","device":"SWD\\WINTUN\\m","deviceName":"Meta Tunnel","requestedAt":"2026-12-29 19:30:00","requestedBy":"gui","note":""}}"#
            );
            let request = KillRequest::from_json(&text).expect("parse");
            assert_eq!(request.decision_word(), word);
            assert_eq!(request.device_name, "Meta Tunnel");
            assert_eq!(request.requested_by, "gui");
        }
        // An unparseable file yields the default (empty decision), which `handle_kill` records as `refused`.
        let empty = KillRequest::from_json("not json").unwrap_or_default();
        assert_eq!(empty.decision_word(), "");
    }

    /// K4: active takeover never bypasses the strong-kill consent or its closed gates.
    #[test]
    fn k4_takeover_reuses_the_strong_kill_gate_without_bypassing_it() {
        let sup = Supervisor::new(SupervisorConfig::for_root(std::env::temp_dir()));
        let mut status = StatusSnapshot::default();
        assert!(sup.takeover_kill_gate(&status).is_none(), "no offer means no block");

        status.audit.kill.state = "offered".into();
        status.audit.kill.device_name = "Meta Tunnel".into();
        status.audit.kill.device = "SWD\\WINTUN\\{meta}".into();
        status.audit.kill.evidence = "foreign-holder,route-holds-default".into();
        let block = sup.takeover_kill_gate(&status).expect("must block on an open offer");
        assert!(block.contains("Meta Tunnel") && block.contains("强杀申请待点头"));
        // v6.1.2: the pill that shows this string must not leak the device-instance path or the evidence codes.
        assert!(!block.contains("SWD"), "no device path in user-facing text: {block}");
        assert!(!block.contains('{'), "no GUID in user-facing text: {block}");
        assert!(!block.contains("foreign-holder"), "no evidence codes in user-facing text: {block}");

        for (word, plain) in [
            ("cooling", "冷却"),
            ("capped", "上限"),
            ("silenced", "不再动它"),
        ] {
            status.audit.kill.state = "skipped".into();
            status.audit.kill.skip_reason = word.into();
            let block = sup.takeover_kill_gate(&status).unwrap_or_else(|| panic!("{word} must block"));
            assert!(block.contains(plain), "{word} reads as plain text: {block}");
            assert!(!block.contains(word), "{word} code word must not reach the UI: {block}");
        }
        for word in ["no-leak", "no-foreign-device", "foreign-no-default-route", "restored"] {
            status.audit.kill.skip_reason = word.into();
            assert!(sup.takeover_kill_gate(&status).is_none(), "{word} lets takeover proceed");
        }
    }

    /// K2/K6: the four takeover log lines are the named evidence contract and the ceiling is 30 s.
    #[test]
    fn k2_takeover_log_words_and_timeout_ceiling() {
        assert_eq!(TAKEOVER_TIMEOUT_MS, 30_000);
        assert_eq!(live::SAMPLE_PERIOD, Duration::from_secs(1));
        let mut status = StatusSnapshot::default();
        status.takeover.set_state(TakeoverState::Entering, "20:00:00");
        assert!(status.takeover.in_flight());
        assert_eq!(status.takeover.timeout_ms, TAKEOVER_TIMEOUT_MS);
        status.takeover.set_state(TakeoverState::Standby, "20:00:32");
        status.takeover.intent = "takeover".into();
        status.takeover.reason = "timeout-30s".into();
        assert!(status.takeover.intent_mismatch());
        assert_eq!(status.takeover.verify, "");
    }
}
