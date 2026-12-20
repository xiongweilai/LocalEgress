//! The takeover lease: `data\state.json` guarded by the `Global\LocalEgress.state` mutex.
//!
//! Contract §3 and invariant 5. The lease answers one question — "may this process touch the machine's
//! network state right now?" — and it answers it in two layers:
//!
//! * the **kernel mutex** proves no live process holds it (a crashed process loses it automatically);
//! * the **journal** records who claims to hold it, in what phase, so a second process can explain *why* it
//!   is stepping back instead of silently overwriting the record.
//!
//! States: `ACQUIRING → ACTIVE → RELEASING`. Every write goes through [`fsx::atomic_write`], so a reader never
//! sees half a journal. A journal that still says `ACTIVE` but is older than `stale_after` is taken over with a
//! recorded reason; a fresh `ACTIVE` journal is never overwritten.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use crate::fsx::{self, local_stamp};
use crate::journal::StateJournal;
use crate::win::mutex::{MutexError, NamedMutex};

/// `leaseOwner` written into `status.json` by the service (contract §3).
pub const LEASE_OWNER: &str = "LocalEgress service";
/// Production mutex name.
pub const DEFAULT_MUTEX_NAME: &str = r"Global\LocalEgress.state";
pub const PHASE_ACQUIRING: &str = "ACQUIRING";
pub const PHASE_ACTIVE: &str = "ACTIVE";
pub const PHASE_RELEASING: &str = "RELEASING";
/// A journal older than this is treated as abandoned rather than live.
pub const DEFAULT_STALE_AFTER: Duration = Duration::from_secs(90);

/// The three phases of the lease.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LeasePhase {
    Acquiring,
    Active,
    Releasing,
}

impl LeasePhase {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Acquiring => PHASE_ACQUIRING,
            Self::Active => PHASE_ACTIVE,
            Self::Releasing => PHASE_RELEASING,
        }
    }

    pub fn parse(text: &str) -> Option<Self> {
        match text.trim() {
            PHASE_ACQUIRING => Some(Self::Acquiring),
            PHASE_ACTIVE => Some(Self::Active),
            PHASE_RELEASING => Some(Self::Releasing),
            _ => None,
        }
    }
}

impl std::fmt::Display for LeasePhase {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

/// How to acquire a lease. Builders keep the lab overrides explicit instead of a six-argument call.
#[derive(Debug, Clone)]
pub struct LeaseOptions {
    /// `<root>\data\state.json`.
    pub state_path: PathBuf,
    /// Kernel mutex name; production uses [`DEFAULT_MUTEX_NAME`], tests pass a unique suffix.
    pub mutex_name: String,
    /// Age after which an `ACTIVE` journal counts as abandoned.
    pub stale_after: Duration,
    /// Fixed lease id (tests); `None` generates one.
    pub lease_id: Option<String>,
}

impl LeaseOptions {
    pub fn new(state_path: impl Into<PathBuf>) -> Self {
        Self {
            state_path: state_path.into(),
            mutex_name: DEFAULT_MUTEX_NAME.to_string(),
            stale_after: DEFAULT_STALE_AFTER,
            lease_id: None,
        }
    }

    pub fn with_mutex_name(mut self, name: impl Into<String>) -> Self {
        self.mutex_name = name.into();
        self
    }

    pub fn with_stale_after(mut self, stale: Duration) -> Self {
        self.stale_after = stale;
        self
    }

    pub fn with_lease_id(mut self, id: impl Into<String>) -> Self {
        self.lease_id = Some(id.into());
        self
    }
}

/// A previous lease that this acquisition took over, with the reason it was not honoured.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Takeover {
    pub previous_lease_id: String,
    pub previous_phase: String,
    pub age: Duration,
    pub reason: String,
}

/// Why a lease could not be acquired.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LeaseError {
    /// A live lease exists: step back and let its owner finish.
    Busy {
        lease_id: String,
        phase: String,
        age: Duration,
    },
    Mutex(MutexError),
    Io(String),
}

impl std::fmt::Display for LeaseError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Busy { lease_id, phase, age } => write!(
                f,
                "another LocalEgress instance holds the lease {lease_id} in phase {phase} (age {}s)",
                age.as_secs()
            ),
            Self::Mutex(err) => write!(f, "lease mutex: {err}"),
            Self::Io(message) => f.write_str(message),
        }
    }
}

impl std::error::Error for LeaseError {}

/// A held lease. Dropping it writes `RELEASING` and releases the mutex; nothing else is required.
#[derive(Debug)]
pub struct Lease {
    journal: StateJournal,
    state_path: PathBuf,
    /// Held for the lifetime of the guard; the kernel object is the liveness proof. Released on drop.
    _mutex: NamedMutex,
    released: bool,
}

impl Lease {
    pub fn lease_id(&self) -> &str {
        &self.journal.lease_id
    }

    pub fn phase(&self) -> LeasePhase {
        LeasePhase::parse(&self.journal.phase).unwrap_or(LeasePhase::Acquiring)
    }

    pub fn journal(&self) -> &StateJournal {
        &self.journal
    }

    pub fn state_path(&self) -> &Path {
        &self.state_path
    }

    /// Mutate the journal and persist it atomically. The lease fields stay owned by this module.
    pub fn update_journal<F>(&mut self, change: F) -> io::Result<()>
    where
        F: FnOnce(&mut StateJournal),
    {
        change(&mut self.journal);
        self.persist()
    }

    /// `ACQUIRING → ACTIVE` once the supervisor is ready to touch the network.
    pub fn activate(&mut self) -> io::Result<()> {
        if self.phase() == LeasePhase::Active {
            return Ok(());
        }
        self.journal.phase = PHASE_ACTIVE.to_string();
        self.persist()
    }

    /// `* → RELEASING`, written once. The mutex stays held until the guard is dropped, so the next instance
    /// can only take over after this process has finished writing its final snapshot.
    pub fn release(&mut self) -> io::Result<()> {
        if self.released {
            return Ok(());
        }
        let outcome = self.write_releasing();
        self.released = true;
        outcome
    }

    fn write_releasing(&mut self) -> io::Result<()> {
        self.journal.phase = PHASE_RELEASING.to_string();
        self.journal.completed_at = local_stamp();
        self.persist()
    }

    fn persist(&self) -> io::Result<()> {
        let text = serde_json::to_string_pretty(&self.journal)
            .map_err(|err| io::Error::new(io::ErrorKind::InvalidData, err.to_string()))?;
        fsx::atomic_write(&self.state_path, text.as_bytes())
            .map_err(|err| io::Error::new(err.kind(), format!("state.json: {err}")))
    }
}

impl Drop for Lease {
    fn drop(&mut self) {
        if !self.released {
            // Best effort: a failure here must not panic in a Drop, and the mutex release below is what
            // actually unblocks the next instance.
            let _ = self.write_releasing();
            self.released = true;
        }
    }
}

impl Lease {
    /// Take the lease, creating or adopting `data\state.json`.
    ///
    /// Returns the guard and, when an abandoned journal was taken over, the note explaining it.
    pub fn acquire(options: &LeaseOptions) -> Result<(Lease, Option<Takeover>), LeaseError> {
        let mutex = NamedMutex::acquire(&options.mutex_name).map_err(LeaseError::Mutex)?;

        let existing = read_journal(&options.state_path)?;
        let mut takeover = None;

        if let Some(mut journal) = existing {
            let phase = journal.phase.trim().to_string();
            let active = phase.eq_ignore_ascii_case(PHASE_ACTIVE);
            if active && !journal.lease_id.trim().is_empty() {
                let age = age_of(&options.state_path);
                if age <= options.stale_after {
                    // A live lease: step back, and say so. The journal is left exactly as it was.
                    return Err(LeaseError::Busy { lease_id: journal.lease_id, phase, age });
                }
                takeover = Some(Takeover {
                    previous_lease_id: journal.lease_id.clone(),
                    previous_phase: phase.clone(),
                    age,
                    reason: format!(
                        "took over an ACTIVE lease idle for {}s (limit {}s)",
                        age.as_secs(),
                        options.stale_after.as_secs()
                    ),
                });
            } else if !journal.lease_id.trim().is_empty() && phase.eq_ignore_ascii_case(PHASE_RELEASING) {
                takeover = Some(Takeover {
                    previous_lease_id: journal.lease_id.clone(),
                    previous_phase: phase.clone(),
                    age: age_of(&options.state_path),
                    reason: "previous lease ended without cleanup".to_string(),
                });
            }

            // Keep every route/process fact: only the lease fields are ours to rewrite.
            journal.lease_id = options.lease_id.clone().unwrap_or_else(new_lease_id);
            journal.phase = PHASE_ACQUIRING.to_string();
            journal.started_at = local_stamp();
            journal.completed_at = String::new();
            let lease = Lease {
                journal,
                state_path: options.state_path.clone(),
                _mutex: mutex,
                released: false,
            };
            lease
                .persist()
                .map_err(|err| LeaseError::Io(format!("writing the ACQUIRING journal: {err}")))?;
            return Ok((lease, takeover));
        }

        let journal = StateJournal {
            version: 1,
            lease_id: options.lease_id.clone().unwrap_or_else(new_lease_id),
            phase: PHASE_ACQUIRING.to_string(),
            started_at: local_stamp(),
            ..Default::default()
        };
        let lease = Lease {
            journal,
            state_path: options.state_path.clone(),
            _mutex: mutex,
            released: false,
        };
        lease
            .persist()
            .map_err(|err| LeaseError::Io(format!("writing the ACQUIRING journal: {err}")))?;
        Ok((lease, takeover))
    }
}

/// Read the journal, `None` when there is none. An unparseable journal is preserved next to the original
/// before being replaced — losing a route record because of one bad byte would be worse than the mess itself.
fn read_journal(path: &Path) -> Result<Option<StateJournal>, LeaseError> {
    let Some(text) = fsx::read_text(path) else {
        return Ok(None);
    };
    if text.trim().is_empty() {
        return Ok(None);
    }
    match StateJournal::from_json(&text) {
        Ok(journal) => Ok(Some(journal)),
        Err(err) => {
            let backup = path.with_file_name(format!("state.corrupt-{}.json", fsx::utc_compact(SystemTime::now())));
            fsx::atomic_write(&backup, text.as_bytes()).map_err(|write_err| {
                LeaseError::Io(format!(
                    "{} is unreadable ({err}) and the copy to {} failed: {write_err}",
                    path.display(),
                    backup.display()
                ))
            })?;
            Ok(None)
        }
    }
}

fn age_of(path: &Path) -> Duration {
    fs::metadata(path)
        .and_then(|meta| meta.modified())
        .ok()
        .and_then(|modified| SystemTime::now().duration_since(modified).ok())
        .unwrap_or(Duration::ZERO)
}

/// 32 hex characters. Built from the clock, the pid and a per-process counter mixed through xorshift: the id
/// only has to be unique on this machine, never secret, and it must not pull in a random-number crate.
pub fn new_lease_id() -> String {
    use std::sync::atomic::{AtomicU64, Ordering};
    static COUNTER: AtomicU64 = AtomicU64::new(0);

    let nanos = SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .map(|d| d.as_nanos() as u64)
        .unwrap_or(0);
    let mut state = nanos
        ^ (u64::from(std::process::id()) << 32)
        ^ COUNTER.fetch_add(1, Ordering::Relaxed).wrapping_mul(0x9E37_79B9_7F4A_7C15)
        ^ 0x2545_F491_4F6C_DD1D;
    let mut bytes = [0u8; 16];
    for chunk in bytes.chunks_mut(8) {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        for (index, byte) in chunk.iter_mut().enumerate() {
            *byte = (state >> (index * 8)) as u8;
        }
    }
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc;

    fn lab(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "le-r2-lease-{tag}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0)
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join("data")).expect("lab dir");
        dir
    }

    fn lab_mutex(tag: &str) -> String {
        format!(
            r"Global\LocalEgress.r2.lease.{tag}.{}.{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0)
        )
    }

    fn read_back(path: &Path) -> StateJournal {
        StateJournal::from_json(&fsx::read_text(path).expect("journal exists")).expect("parses")
    }

    fn backdate(path: &Path, by: Duration) {
        let file = fs::OpenOptions::new().write(true).open(path).expect("open journal");
        let when = SystemTime::now() - by;
        file.set_times(fs::FileTimes::new().set_modified(when)).expect("set mtime");
    }

    #[test]
    fn phases_advance_and_every_write_lands_on_disk() {
        let root = lab("phases");
        let state = root.join("data").join("state.json");
        let options = LeaseOptions::new(&state).with_mutex_name(lab_mutex("phases"));

        let (mut lease, takeover) = Lease::acquire(&options).expect("acquire");
        assert!(takeover.is_none(), "a fresh directory has nothing to take over");
        assert_eq!(lease.phase(), LeasePhase::Acquiring);
        let written = read_back(&state);
        assert_eq!(written.phase, PHASE_ACQUIRING);
        assert_eq!(written.lease_id, lease.lease_id());
        assert!(!written.started_at.is_empty());
        assert_eq!(written.lease_id.len(), 32);

        lease.activate().expect("activate");
        assert_eq!(lease.phase(), LeasePhase::Active);
        assert_eq!(read_back(&state).phase, PHASE_ACTIVE);

        let id = lease.lease_id().to_string();
        lease.release().expect("release");
        let written = read_back(&state);
        assert_eq!(written.phase, PHASE_RELEASING);
        assert_eq!(written.lease_id, id);
        assert!(!written.completed_at.is_empty(), "release stamps completedAt");
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn a_live_mutex_blocks_a_second_instance() {
        let root = lab("busy");
        let state = root.join("data").join("state.json");
        let mutex_name = lab_mutex("busy-live");

        // A live instance holds both the mutex and a fresh ACTIVE journal.
        let (ready_tx, ready_rx) = mpsc::channel();
        let (release_tx, release_rx) = mpsc::channel::<()>();
        let holder = {
            let state = state.clone();
            let mutex_name = mutex_name.clone();
            std::thread::spawn(move || {
                let options = LeaseOptions::new(&state).with_mutex_name(mutex_name);
                let (mut lease, _) = Lease::acquire(&options).expect("holder acquires");
                lease.activate().expect("holder activates");
                ready_tx.send(lease.lease_id().to_string()).expect("signal");
                let _ = release_rx.recv_timeout(Duration::from_secs(10));
                drop(lease);
            })
        };
        let _held_id = ready_rx.recv_timeout(Duration::from_secs(5)).expect("holder ready");

        let before = fsx::read_text(&state).expect("journal");
        let err = Lease::acquire(&LeaseOptions::new(&state).with_mutex_name(mutex_name.clone()))
            .expect_err("second instance must step back");
        // The kernel lock is the first line of defence, so that is what reports busy here.
        assert_eq!(err, LeaseError::Mutex(MutexError::Busy));
        assert_eq!(fsx::read_text(&state).expect("journal"), before, "journal untouched");

        release_tx.send(()).expect("release holder");
        holder.join().expect("holder thread");
        assert_eq!(read_back(&state).phase, PHASE_RELEASING);
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn a_fresh_active_journal_is_reported_even_with_a_free_mutex() {
        // The mutex can be free while the journal still says ACTIVE (a restart in under a second, or a
        // status write that has not been superseded). The journal must still win: step back and say why.
        let root = lab("busy-journal");
        let state = root.join("data").join("state.json");
        let fresh = StateJournal {
            version: 1,
            lease_id: "fedcba9876543210fedcba9876543210".to_string(),
            phase: PHASE_ACTIVE.to_string(),
            started_at: "2026-12-20 18:52:40".to_string(),
            ..Default::default()
        };
        fsx::atomic_write(&state, serde_json::to_string(&fresh).expect("json").as_bytes()).expect("seed");
        let before = fsx::read_text(&state).expect("journal");

        let err = Lease::acquire(&LeaseOptions::new(&state).with_mutex_name(lab_mutex("busy-journal")))
            .expect_err("a fresh ACTIVE journal blocks");
        match &err {
            LeaseError::Busy { lease_id, phase, age } => {
                assert_eq!(lease_id, &fresh.lease_id);
                assert_eq!(phase, PHASE_ACTIVE);
                assert!(*age <= DEFAULT_STALE_AFTER, "age {}s", age.as_secs());
            }
            other => panic!("expected Busy, got {other:?}"),
        }
        assert!(err.to_string().contains(&fresh.lease_id), "the reason names the owner: {err}");
        assert_eq!(fsx::read_text(&state).expect("journal"), before, "journal untouched");
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn a_stale_active_lease_is_taken_over_with_a_reason() {
        let root = lab("stale");
        let state = root.join("data").join("state.json");
        let mutex_name = lab_mutex("stale");

        // A crashed instance: journal says ACTIVE, no process holds the mutex, mtime is old.
        let stale = StateJournal {
            version: 1,
            lease_id: "0123456789abcdef0123456789abcdef".to_string(),
            phase: PHASE_ACTIVE.to_string(),
            started_at: "2026-12-19 10:00:00".to_string(),
            gateway: "192.168.137.1".to_string(),
            route_may_have_been_added: true,
            ..Default::default()
        };
        fsx::atomic_write(&state, serde_json::to_string(&stale).expect("json").as_bytes()).expect("seed");
        backdate(&state, Duration::from_secs(600));

        let (lease, takeover) = Lease::acquire(&LeaseOptions::new(&state).with_mutex_name(mutex_name))
            .expect("stale lease is recoverable");
        let takeover = takeover.expect("a takeover is always reported");
        assert_eq!(takeover.previous_lease_id, stale.lease_id);
        assert_eq!(takeover.previous_phase, PHASE_ACTIVE);
        assert!(takeover.age >= Duration::from_secs(500), "age {}s", takeover.age.as_secs());
        assert!(takeover.reason.contains("ACTIVE"), "{}", takeover.reason);
        assert_ne!(lease.lease_id(), stale.lease_id, "a takeover gets a fresh id");

        // Route facts survive: recovery still knows the route may be ours to remove.
        assert_eq!(lease.journal().gateway, "192.168.137.1");
        assert!(lease.journal().route_may_have_been_added);
        assert_eq!(read_back(&state).phase, PHASE_ACQUIRING);
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn a_corrupt_journal_is_preserved_before_being_replaced() {
        let root = lab("corrupt");
        let state = root.join("data").join("state.json");
        fsx::atomic_write(&state, b"{\"leaseId\": \"truncated\"").expect("seed");
        let (lease, takeover) = Lease::acquire(&LeaseOptions::new(&state).with_mutex_name(lab_mutex("corrupt")))
            .expect("corrupt journal does not block takeover");
        assert!(takeover.is_none(), "unreadable is not the same as active");

        let saved: Vec<String> = fs::read_dir(root.join("data"))
            .expect("list")
            .filter_map(|entry| entry.ok())
            .map(|entry| entry.file_name().to_string_lossy().into_owned())
            .filter(|name| name.starts_with("state.corrupt-"))
            .collect();
        assert_eq!(saved.len(), 1, "the unreadable original is kept: {saved:?}");
        assert_eq!(read_back(&state).phase, PHASE_ACQUIRING);
        drop(lease);
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn dropping_a_lease_marks_it_releasing() {
        let root = lab("drop");
        let state = root.join("data").join("state.json");
        {
            let (mut lease, _) = Lease::acquire(&LeaseOptions::new(&state).with_mutex_name(lab_mutex("drop")))
                .expect("acquire");
            lease.activate().expect("activate");
        }
        let written = read_back(&state);
        assert_eq!(written.phase, PHASE_RELEASING, "Drop must not leave ACTIVE behind");
        assert!(!written.completed_at.is_empty());
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn lease_ids_are_unique_hex() {
        let first = new_lease_id();
        let second = new_lease_id();
        assert_eq!(first.len(), 32);
        assert!(first.chars().all(|c| c.is_ascii_hexdigit()));
        assert_ne!(first, second);
        assert_ne!(new_lease_id(), new_lease_id());
    }

    #[test]
    fn phases_round_trip_through_text() {
        for phase in [LeasePhase::Acquiring, LeasePhase::Active, LeasePhase::Releasing] {
            assert_eq!(LeasePhase::parse(phase.as_str()), Some(phase));
            assert_eq!(phase.to_string(), phase.as_str());
        }
        assert_eq!(LeasePhase::parse("active"), None, "phases are upper-case");
        assert_eq!(LeasePhase::parse(""), None);
    }
}
